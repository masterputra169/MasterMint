use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use mastermint_core::{
    ChainConfig, ChainRegistry, MintConfig, MintTarget, RpcEndpointProfile, SafetyLimits,
    TargetStatus, TxRecord, TxStatus, WalletGroup,
};
use serde::{Deserialize, Serialize};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use std::str::FromStr;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("record not found: {0}")]
    NotFound(String),
}

pub type StorageResult<T> = Result<T, StorageError>;

/// Metadata for a wallet stored in SQLite (private keys NEVER live in SQLite — only in the encrypted vault!).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredWalletMeta {
    pub address: String,
    pub label: String,
    pub group_name: String,
    pub derivation_path: Option<String>,
    pub created_at: DateTime<Utc>,
}

fn default_true() -> bool {
    true
}

/// Application-wide persisted settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSettings {
    pub default_chain_id: u64,
    pub safety: SafetyLimits,
    pub default_gas_buffer_pct: u32,
    pub auto_rbf_enabled: bool,
    pub auto_rbf_interval_secs: u64,
    #[serde(default = "default_true")]
    pub ui_simple_mode: bool,
    #[serde(default)]
    pub github_repo: Option<String>,
    #[serde(default)]
    pub opensea_api_key: Option<String>,
    #[serde(default)]
    pub etherscan_api_key: Option<String>,
    #[serde(default)]
    pub reservoir_api_key: Option<String>,
    #[serde(default)]
    pub discord_webhook_url: Option<String>,
    #[serde(default)]
    pub telegram_bot_token: Option<String>,
    #[serde(default)]
    pub telegram_chat_id: Option<String>,
    #[serde(default)]
    pub auto_sweep_enabled: bool,
    #[serde(default)]
    pub auto_sweep_destination: Option<String>,
    /// Saved API keys per 1-click RPC provider slug (`alchemy`, `infura`, `drpc`, `helius`).
    #[serde(default)]
    pub rpc_provider_keys: std::collections::BTreeMap<String, String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            default_chain_id: 1,
            safety: SafetyLimits::default(),
            default_gas_buffer_pct: 20,
            auto_rbf_enabled: false,
            auto_rbf_interval_secs: 15,
            ui_simple_mode: true,
            github_repo: None,
            opensea_api_key: None,
            etherscan_api_key: None,
            reservoir_api_key: None,
            discord_webhook_url: None,
            telegram_bot_token: None,
            telegram_chat_id: None,
            auto_sweep_enabled: false,
            auto_sweep_destination: None,
            rpc_provider_keys: std::collections::BTreeMap::new(),
        }
    }
}

/// Default application data directory (`%APPDATA%\MasterMint` on Windows).
pub fn default_data_dir() -> PathBuf {
    if let Some(dirs) = directories::ProjectDirs::from("io", "MasterMint", "MasterMint") {
        dirs.data_local_dir().to_path_buf()
    } else {
        PathBuf::from(".mastermint")
    }
}

pub fn default_db_path() -> PathBuf {
    default_data_dir().join("mastermint.db")
}

pub fn default_vault_path() -> PathBuf {
    default_data_dir().join("vault.json")
}

/// Embedded async SQLite repository for MasterMint.
#[derive(Debug, Clone)]
pub struct Storage {
    pool: SqlitePool,
}

impl Storage {
    pub async fn open_default() -> StorageResult<Self> {
        Self::open_path(&default_db_path()).await
    }

    pub async fn open_path(path: &Path) -> StorageResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let url = format!("sqlite://{}", path.to_string_lossy().replace('\\', "/"));
        let opts = SqliteConnectOptions::from_str(&url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(std::time::Duration::from_secs(5))
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await?;
        let storage = Self { pool };
        storage.migrate().await?;
        storage.seed_missing_default_chains().await?;
        storage.seed_missing_default_rpcs().await?;
        storage.repair_dead_default_rpcs().await?;
        storage.seed_missing_backup_rpcs().await?;
        Ok(storage)
    }

    pub async fn open_in_memory() -> StorageResult<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        let storage = Self { pool };
        storage.migrate().await?;
        storage.seed_missing_default_chains().await?;
        Ok(storage)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    async fn migrate(&self) -> StorageResult<()> {
        let statements = [
            r#"
            CREATE TABLE IF NOT EXISTS targets (
                id TEXT PRIMARY KEY NOT NULL,
                label TEXT NOT NULL,
                source_url TEXT,
                config_json TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS wallet_groups (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT UNIQUE NOT NULL,
                description TEXT,
                created_at TEXT NOT NULL
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS wallet_metadata (
                address TEXT PRIMARY KEY NOT NULL,
                label TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT 'default',
                derivation_path TEXT,
                created_at TEXT NOT NULL
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS rpc_endpoints (
                id TEXT PRIMARY KEY NOT NULL,
                chain_id INTEGER NOT NULL,
                label TEXT NOT NULL,
                http_url TEXT NOT NULL,
                ws_url TEXT,
                priority INTEGER NOT NULL DEFAULT 10,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_latency_ms INTEGER
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS tx_history (
                id TEXT PRIMARY KEY NOT NULL,
                target_id TEXT,
                chain_id INTEGER NOT NULL,
                wallet_address TEXT NOT NULL,
                tx_hash TEXT NOT NULL,
                nonce INTEGER NOT NULL,
                max_fee_wei TEXT NOT NULL,
                priority_fee_wei TEXT NOT NULL,
                gas_limit INTEGER NOT NULL,
                gas_used INTEGER,
                value_wei TEXT NOT NULL,
                status TEXT NOT NULL,
                mev_mode TEXT NOT NULL,
                minted_token_ids_json TEXT NOT NULL DEFAULT '[]',
                error_message TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
            r#"
            CREATE INDEX IF NOT EXISTS idx_tx_history_tx_hash ON tx_history (tx_hash)
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS abi_cache (
                chain_id INTEGER NOT NULL,
                address TEXT NOT NULL,
                abi_json TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (chain_id, address)
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY NOT NULL,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
            r#"
            CREATE TABLE IF NOT EXISTS chains (
                slug TEXT PRIMARY KEY NOT NULL,
                chain_id INTEGER NOT NULL,
                config_json TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 100,
                updated_at TEXT NOT NULL
            )
            "#,
        ];

        for sql in statements {
            sqlx::query(sql).execute(&self.pool).await?;
        }
        Ok(())
    }

    /// Seeds any newly added built-in chains into existing DBs and backfills
    /// empty or erroneous `etherscan.io` explorer URLs for non-mainnet chains.
    async fn seed_missing_default_chains(&self) -> StorageResult<()> {
        let existing = self.list_chains().await?;
        if existing.is_empty() {
            for (idx, chain) in ChainRegistry::builtin_chains().into_iter().enumerate() {
                self.upsert_chain_with_order(&chain, idx as i64).await?;
            }
            return Ok(());
        }

        // 1. Backfill empty or wrong etherscan.io explorer URLs on existing chains.
        for mut chain in existing.clone() {
            let trimmed = chain.explorer_url.trim().trim_end_matches('/');
            let wrong_eth = chain.chain_id != 1
                && (trimmed.eq_ignore_ascii_case("https://etherscan.io")
                    || trimmed.eq_ignore_ascii_case("http://etherscan.io"));
            if trimmed.is_empty() || wrong_eth {
                let canonical = ChainRegistry::explorer_base_url(chain.chain_id, None);
                if canonical != trimmed {
                    chain.explorer_url = canonical;
                    self.upsert_chain(&chain).await?;
                }
            }
        }

        // 2. Insert any built-in chains missing by slug and chain_id.
        let existing_slugs: std::collections::HashSet<String> = existing
            .iter()
            .map(|c| c.slug.trim().to_ascii_lowercase())
            .collect();
        let existing_ids: std::collections::HashSet<u64> =
            existing.iter().map(|c| c.chain_id).collect();
        let max_order: Option<i64> = sqlx::query_scalar("SELECT MAX(sort_order) FROM chains")
            .fetch_one(&self.pool)
            .await?;
        let mut next_order = max_order.unwrap_or(0) + 1;

        for chain in ChainRegistry::builtin_chains() {
            let slug = chain.slug.trim().to_ascii_lowercase();
            if !existing_slugs.contains(&slug) && !existing_ids.contains(&chain.chain_id) {
                self.upsert_chain_with_order(&chain, next_order).await?;
                next_order += 1;
            }
        }
        Ok(())
    }

    pub async fn list_chains(&self) -> StorageResult<Vec<ChainConfig>> {
        let rows = sqlx::query("SELECT config_json FROM chains ORDER BY sort_order ASC, slug ASC")
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let json: String = row.try_get("config_json")?;
            out.push(serde_json::from_str(&json)?);
        }
        Ok(out)
    }

    async fn upsert_chain_with_order(
        &self,
        chain: &ChainConfig,
        sort_order: i64,
    ) -> StorageResult<()> {
        let slug = chain.slug.trim().to_ascii_lowercase();
        let mut normalized = chain.clone();
        normalized.slug = slug.clone();
        let config_json = serde_json::to_string(&normalized)?;
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO chains (slug, chain_id, config_json, sort_order, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(slug) DO UPDATE SET
                chain_id = excluded.chain_id,
                config_json = excluded.config_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&slug)
        .bind(normalized.chain_id as i64)
        .bind(config_json)
        .bind(sort_order)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn upsert_chain(&self, chain: &ChainConfig) -> StorageResult<()> {
        let existing_order: Option<i64> =
            sqlx::query_scalar("SELECT sort_order FROM chains WHERE slug = ?1")
                .bind(chain.slug.trim().to_ascii_lowercase())
                .fetch_optional(&self.pool)
                .await?;
        let order = match existing_order {
            Some(o) => o,
            None => {
                let max_order: Option<i64> =
                    sqlx::query_scalar("SELECT MAX(sort_order) FROM chains")
                        .fetch_one(&self.pool)
                        .await?;
                max_order.unwrap_or(0) + 1
            }
        };
        self.upsert_chain_with_order(chain, order).await
    }

    pub async fn delete_chain(&self, slug: &str) -> StorageResult<bool> {
        let res = sqlx::query("DELETE FROM chains WHERE slug = ?1")
            .bind(slug.trim().to_ascii_lowercase())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn reset_default_chains(&self) -> StorageResult<()> {
        sqlx::query("DELETE FROM chains")
            .execute(&self.pool)
            .await?;
        self.seed_missing_default_chains().await
    }

    async fn seed_missing_default_rpcs(&self) -> StorageResult<()> {
        let existing = self.list_rpcs(None).await?;
        let existing_chain_ids: std::collections::HashSet<u64> =
            existing.iter().map(|r| r.chain_id).collect();
        for chain in ChainRegistry::builtin_chains() {
            if existing_chain_ids.contains(&chain.chain_id) {
                continue;
            }
            let profile = RpcEndpointProfile {
                id: Uuid::new_v4(),
                chain_id: chain.chain_id,
                label: format!("{} (Public)", chain.name),
                http_url: chain.default_rpc_url,
                ws_url: chain.default_ws_url,
                priority: 10,
                enabled: true,
                last_latency_ms: None,
            };
            self.upsert_rpc(&profile).await?;
        }
        Ok(())
    }

    /// Seeds live-verified public failover RPC endpoints (`priority: 20..25`) so
    /// MasterMint's hedged reads & failover work out-of-the-box without API keys.
    async fn seed_missing_backup_rpcs(&self) -> StorageResult<()> {
        let backups: &[(u64, &str, &str, Option<&str>, u32)] = &[
            // Mainnets (verified live)
            (
                1,
                "Ethereum (dRPC Public)",
                "https://eth.drpc.org",
                Some("wss://eth.drpc.org"),
                20,
            ),
            (
                8453,
                "Base (dRPC Public)",
                "https://base.drpc.org",
                Some("wss://base.drpc.org"),
                20,
            ),
            (
                42161,
                "Arbitrum (dRPC Public)",
                "https://arbitrum.drpc.org",
                Some("wss://arbitrum.drpc.org"),
                20,
            ),
            (
                42161,
                "Arbitrum (PublicNode)",
                "https://arbitrum-one-rpc.publicnode.com",
                Some("wss://arbitrum-one-rpc.publicnode.com"),
                25,
            ),
            (
                56,
                "BNB (BlastAPI Public)",
                "https://bsc-mainnet.public.blastapi.io",
                None,
                20,
            ),
            // Testnets (verified live)
            (
                11155111,
                "Sepolia (dRPC Public)",
                "https://sepolia.drpc.org",
                Some("wss://sepolia.drpc.org"),
                20,
            ),
            (
                84532,
                "Base Sepolia (dRPC Public)",
                "https://base-sepolia.drpc.org",
                Some("wss://base-sepolia.drpc.org"),
                20,
            ),
            (
                84532,
                "Base Sepolia (PublicNode)",
                "https://base-sepolia-rpc.publicnode.com",
                Some("wss://base-sepolia-rpc.publicnode.com"),
                25,
            ),
            (
                421614,
                "Arbitrum Sepolia (PublicNode)",
                "https://arbitrum-sepolia-rpc.publicnode.com",
                Some("wss://arbitrum-sepolia-rpc.publicnode.com"),
                20,
            ),
            (
                11155420,
                "Optimism Sepolia (PublicNode)",
                "https://optimism-sepolia-rpc.publicnode.com",
                Some("wss://optimism-sepolia-rpc.publicnode.com"),
                20,
            ),
            (
                97,
                "BNB Testnet (PublicNode)",
                "https://bsc-testnet-rpc.publicnode.com",
                Some("wss://bsc-testnet-rpc.publicnode.com"),
                20,
            ),
            (
                80002,
                "Polygon Amoy (PublicNode)",
                "https://polygon-amoy-bor-rpc.publicnode.com",
                Some("wss://polygon-amoy-bor-rpc.publicnode.com"),
                20,
            ),
            (
                43113,
                "Avalanche Fuji (PublicNode)",
                "https://avalanche-fuji-c-chain-rpc.publicnode.com",
                Some("wss://avalanche-fuji-c-chain-rpc.publicnode.com"),
                20,
            ),
        ];

        let existing = self.list_rpcs(None).await?;
        let existing_pairs: std::collections::HashSet<(u64, String)> = existing
            .iter()
            .map(|r| {
                (
                    r.chain_id,
                    r.http_url.trim().trim_end_matches('/').to_ascii_lowercase(),
                )
            })
            .collect();

        for &(chain_id, label, http_url, ws_url, priority) in backups {
            let norm = http_url.trim_end_matches('/').to_ascii_lowercase();
            if existing_pairs.contains(&(chain_id, norm)) {
                continue;
            }
            let profile = RpcEndpointProfile {
                id: Uuid::new_v4(),
                chain_id,
                label: label.to_string(),
                http_url: http_url.to_string(),
                ws_url: ws_url.map(|s| s.to_string()),
                priority,
                enabled: true,
                last_latency_ms: None,
            };
            self.upsert_rpc(&profile).await?;
        }
        Ok(())
    }

    async fn repair_dead_default_rpcs(&self) -> StorageResult<()> {
        let replacements = [
            (
                "https://eth.llamarpc.com",
                "https://ethereum-rpc.publicnode.com",
            ),
            (
                "https://mainnet.base.org",
                "https://base-rpc.publicnode.com",
            ),
            (
                "https://bsc-dataseed.binance.org",
                "https://bsc-rpc.publicnode.com",
            ),
        ];
        for (old_url, new_url) in replacements {
            let pattern = format!("%{old_url}%");
            sqlx::query(
                "UPDATE chains SET config_json = REPLACE(config_json, ?2, ?1) WHERE config_json LIKE ?3",
            )
            .bind(new_url)
            .bind(old_url)
            .bind(&pattern)
            .execute(&self.pool)
            .await?;
            sqlx::query("UPDATE rpc_endpoints SET http_url = ?1 WHERE http_url = ?2")
                .bind(new_url)
                .bind(old_url)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    // ---- Targets CRUD ----

    pub async fn create_target(&self, target: &MintTarget) -> StorageResult<()> {
        let config_json = serde_json::to_string(&target.config)?;
        let status = serde_json::to_string(&target.status)?;
        sqlx::query(
            r#"
            INSERT INTO targets (id, label, source_url, config_json, status, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
        )
        .bind(target.id.to_string())
        .bind(&target.label)
        .bind(&target.source_url)
        .bind(config_json)
        .bind(status)
        .bind(target.created_at.to_rfc3339())
        .bind(target.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_target(&self, id: Uuid) -> StorageResult<Option<MintTarget>> {
        let row = sqlx::query(
            "SELECT id, label, source_url, config_json, status, created_at, updated_at FROM targets WHERE id = ?1",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some(row) => Ok(Some(row_to_target(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_targets(&self) -> StorageResult<Vec<MintTarget>> {
        let rows = sqlx::query(
            "SELECT id, label, source_url, config_json, status, created_at, updated_at FROM targets ORDER BY created_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_target).collect()
    }

    pub async fn update_target(&self, target: &MintTarget) -> StorageResult<()> {
        let config_json = serde_json::to_string(&target.config)?;
        let status = serde_json::to_string(&target.status)?;
        let result = sqlx::query(
            r#"
            UPDATE targets
            SET label = ?2, source_url = ?3, config_json = ?4, status = ?5, updated_at = ?6
            WHERE id = ?1
            "#,
        )
        .bind(target.id.to_string())
        .bind(&target.label)
        .bind(&target.source_url)
        .bind(config_json)
        .bind(status)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(StorageError::NotFound(format!("target {}", target.id)));
        }
        Ok(())
    }

    pub async fn update_target_status(&self, id: Uuid, status: TargetStatus) -> StorageResult<()> {
        let status_str = serde_json::to_string(&status)?;
        let result = sqlx::query("UPDATE targets SET status = ?2, updated_at = ?3 WHERE id = ?1")
            .bind(id.to_string())
            .bind(status_str)
            .bind(Utc::now().to_rfc3339())
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 {
            return Err(StorageError::NotFound(format!("target {id}")));
        }
        Ok(())
    }

    pub async fn delete_target(&self, id: Uuid) -> StorageResult<bool> {
        let result = sqlx::query("DELETE FROM targets WHERE id = ?1")
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    // ---- Wallet Metadata & Groups ----

    pub async fn upsert_wallet_meta(&self, meta: &StoredWalletMeta) -> StorageResult<()> {
        sqlx::query(
            r#"
            INSERT INTO wallet_metadata (address, label, group_name, derivation_path, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(address) DO UPDATE SET
                label = excluded.label,
                group_name = excluded.group_name,
                derivation_path = excluded.derivation_path
            "#,
        )
        .bind(meta.address.to_ascii_lowercase())
        .bind(&meta.label)
        .bind(&meta.group_name)
        .bind(&meta.derivation_path)
        .bind(meta.created_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_wallets(&self) -> StorageResult<Vec<StoredWalletMeta>> {
        let rows = sqlx::query(
            "SELECT address, label, group_name, derivation_path, created_at FROM wallet_metadata ORDER BY created_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let created_str: String = r.try_get("created_at")?;
            let created_at = DateTime::parse_from_rfc3339(&created_str)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            out.push(StoredWalletMeta {
                address: r.try_get("address")?,
                label: r.try_get("label")?,
                group_name: r.try_get("group_name")?,
                derivation_path: r.try_get("derivation_path")?,
                created_at,
            });
        }
        Ok(out)
    }

    pub async fn delete_wallet_meta(&self, address: &str) -> StorageResult<bool> {
        let res = sqlx::query("DELETE FROM wallet_metadata WHERE address = ?1")
            .bind(address.to_ascii_lowercase())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn upsert_wallet_group(&self, group: &WalletGroup) -> StorageResult<()> {
        sqlx::query(
            r#"
            INSERT INTO wallet_groups (id, name, description, created_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(name) DO UPDATE SET description = excluded.description
            "#,
        )
        .bind(group.id.to_string())
        .bind(&group.name)
        .bind(&group.description)
        .bind(group.created_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_wallet_groups(&self) -> StorageResult<Vec<WalletGroup>> {
        let rows = sqlx::query(
            "SELECT id, name, description, created_at FROM wallet_groups ORDER BY name ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let id_str: String = r.try_get("id")?;
            let created_str: String = r.try_get("created_at")?;
            out.push(WalletGroup {
                id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
                name: r.try_get("name")?,
                description: r.try_get("description")?,
                created_at: DateTime::parse_from_rfc3339(&created_str)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            });
        }
        Ok(out)
    }

    // ---- RPC Endpoints ----

    pub async fn upsert_rpc(&self, rpc: &RpcEndpointProfile) -> StorageResult<()> {
        sqlx::query(
            r#"
            INSERT INTO rpc_endpoints (id, chain_id, label, http_url, ws_url, priority, enabled, last_latency_ms)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT(id) DO UPDATE SET
                chain_id = excluded.chain_id,
                label = excluded.label,
                http_url = excluded.http_url,
                ws_url = excluded.ws_url,
                priority = excluded.priority,
                enabled = excluded.enabled,
                last_latency_ms = excluded.last_latency_ms
            "#,
        )
        .bind(rpc.id.to_string())
        .bind(rpc.chain_id as i64)
        .bind(&rpc.label)
        .bind(&rpc.http_url)
        .bind(&rpc.ws_url)
        .bind(rpc.priority as i64)
        .bind(if rpc.enabled { 1i64 } else { 0i64 })
        .bind(rpc.last_latency_ms.map(|v| v as i64))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_rpcs(&self, chain_id: Option<u64>) -> StorageResult<Vec<RpcEndpointProfile>> {
        let rows = if let Some(cid) = chain_id {
            sqlx::query(
                "SELECT id, chain_id, label, http_url, ws_url, priority, enabled, last_latency_ms FROM rpc_endpoints WHERE chain_id = ?1 ORDER BY priority ASC",
            )
            .bind(cid as i64)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT id, chain_id, label, http_url, ws_url, priority, enabled, last_latency_ms FROM rpc_endpoints ORDER BY chain_id ASC, priority ASC",
            )
            .fetch_all(&self.pool)
            .await?
        };

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let id_str: String = r.try_get("id")?;
            let cid: i64 = r.try_get("chain_id")?;
            let prio: i64 = r.try_get("priority")?;
            let enabled: i64 = r.try_get("enabled")?;
            let lat: Option<i64> = r.try_get("last_latency_ms")?;
            out.push(RpcEndpointProfile {
                id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
                chain_id: cid as u64,
                label: r.try_get("label")?,
                http_url: r.try_get("http_url")?,
                ws_url: r.try_get("ws_url")?,
                priority: prio as u32,
                enabled: enabled != 0,
                last_latency_ms: lat.map(|v| v as u64),
            });
        }
        Ok(out)
    }

    pub async fn delete_rpc(&self, id: Uuid) -> StorageResult<bool> {
        let res = sqlx::query("DELETE FROM rpc_endpoints WHERE id = ?1")
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // ---- Transaction History ----

    pub async fn insert_tx(&self, tx: &TxRecord) -> StorageResult<()> {
        let status = serde_json::to_string(&tx.status)?;
        let mev = serde_json::to_string(&tx.mev_mode)?;
        let tokens = serde_json::to_string(&tx.minted_token_ids)?;
        sqlx::query(
            r#"
            INSERT INTO tx_history (
                id, target_id, chain_id, wallet_address, tx_hash, nonce,
                max_fee_wei, priority_fee_wei, gas_limit, gas_used, value_wei,
                status, mev_mode, minted_token_ids_json, error_message, created_at, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            "#,
        )
        .bind(tx.id.to_string())
        .bind(tx.target_id.map(|id| id.to_string()))
        .bind(tx.chain_id as i64)
        .bind(&tx.wallet_address)
        .bind(tx.tx_hash.to_ascii_lowercase())
        .bind(tx.nonce as i64)
        .bind(&tx.max_fee_wei)
        .bind(&tx.priority_fee_wei)
        .bind(tx.gas_limit as i64)
        .bind(tx.gas_used.map(|g| g as i64))
        .bind(&tx.value_wei)
        .bind(status)
        .bind(mev)
        .bind(tokens)
        .bind(&tx.error_message)
        .bind(tx.created_at.to_rfc3339())
        .bind(tx.updated_at.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_tx_status(
        &self,
        tx_hash: &str,
        status: TxStatus,
        gas_used: Option<u64>,
        minted_token_ids: &[String],
        error_message: Option<&str>,
    ) -> StorageResult<()> {
        let status_str = serde_json::to_string(&status)?;
        let tokens = serde_json::to_string(minted_token_ids)?;
        sqlx::query(
            r#"
            UPDATE tx_history
            SET status = ?2, gas_used = COALESCE(?3, gas_used),
                minted_token_ids_json = ?4, error_message = COALESCE(?5, error_message),
                updated_at = ?6
            WHERE tx_hash = ?1
            "#,
        )
        .bind(tx_hash.to_ascii_lowercase())
        .bind(status_str)
        .bind(gas_used.map(|g| g as i64))
        .bind(tokens)
        .bind(error_message)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_txs(&self, limit: u32) -> StorageResult<Vec<TxRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, target_id, chain_id, wallet_address, tx_hash, nonce,
                   max_fee_wei, priority_fee_wei, gas_limit, gas_used, value_wei,
                   status, mev_mode, minted_token_ids_json, error_message, created_at, updated_at
            FROM tx_history
            ORDER BY created_at DESC
            LIMIT ?1
            "#,
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_tx).collect()
    }

    pub async fn get_tx_by_hash(&self, tx_hash: &str) -> StorageResult<Option<TxRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, target_id, chain_id, wallet_address, tx_hash, nonce,
                   max_fee_wei, priority_fee_wei, gas_limit, gas_used, value_wei,
                   status, mev_mode, minted_token_ids_json, error_message, created_at, updated_at
            FROM tx_history
            WHERE tx_hash = ?1
            LIMIT 1
            "#,
        )
        .bind(tx_hash.to_ascii_lowercase())
        .fetch_optional(&self.pool)
        .await?;
        match row {
            Some(r) => Ok(Some(row_to_tx(&r)?)),
            None => Ok(None),
        }
    }

    // ---- ABI Cache ----

    pub async fn cache_abi(
        &self,
        chain_id: u64,
        address: &str,
        abi_json: &str,
    ) -> StorageResult<()> {
        sqlx::query(
            r#"
            INSERT INTO abi_cache (chain_id, address, abi_json, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(chain_id, address) DO UPDATE SET
                abi_json = excluded.abi_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(chain_id as i64)
        .bind(address.to_ascii_lowercase())
        .bind(abi_json)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_cached_abi(
        &self,
        chain_id: u64,
        address: &str,
    ) -> StorageResult<Option<String>> {
        let abi: Option<String> = sqlx::query_scalar(
            "SELECT abi_json FROM abi_cache WHERE chain_id = ?1 AND address = ?2",
        )
        .bind(chain_id as i64)
        .bind(address.to_ascii_lowercase())
        .fetch_optional(&self.pool)
        .await?;
        Ok(abi)
    }

    // ---- App Settings ----

    pub async fn load_settings(&self) -> StorageResult<AppSettings> {
        let json: Option<String> =
            sqlx::query_scalar("SELECT value_json FROM app_settings WHERE key = 'app_settings'")
                .fetch_optional(&self.pool)
                .await?;
        match json {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub async fn save_settings(&self, settings: &AppSettings) -> StorageResult<()> {
        let json = serde_json::to_string(settings)?;
        sqlx::query(
            r#"
            INSERT INTO app_settings (key, value_json, updated_at)
            VALUES ('app_settings', ?1, ?2)
            ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
            "#,
        )
        .bind(json)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

fn row_to_target(row: &sqlx::sqlite::SqliteRow) -> StorageResult<MintTarget> {
    let id_str: String = row.try_get("id")?;
    let config_json: String = row.try_get("config_json")?;
    let status_json: String = row.try_get("status")?;
    let created_str: String = row.try_get("created_at")?;
    let updated_str: String = row.try_get("updated_at")?;

    let config: MintConfig = serde_json::from_str(&config_json)?;
    let status: TargetStatus = serde_json::from_str(&status_json)?;

    Ok(MintTarget {
        id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
        label: row.try_get("label")?,
        source_url: row.try_get("source_url")?,
        config,
        status,
        created_at: DateTime::parse_from_rfc3339(&created_str)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
        updated_at: DateTime::parse_from_rfc3339(&updated_str)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
    })
}

fn row_to_tx(row: &sqlx::sqlite::SqliteRow) -> StorageResult<TxRecord> {
    let id_str: String = row.try_get("id")?;
    let target_id_str: Option<String> = row.try_get("target_id")?;
    let chain_id: i64 = row.try_get("chain_id")?;
    let nonce: i64 = row.try_get("nonce")?;
    let gas_limit: i64 = row.try_get("gas_limit")?;
    let gas_used: Option<i64> = row.try_get("gas_used")?;
    let status_json: String = row.try_get("status")?;
    let mev_json: String = row.try_get("mev_mode")?;
    let tokens_json: String = row.try_get("minted_token_ids_json")?;
    let created_str: String = row.try_get("created_at")?;
    let updated_str: String = row.try_get("updated_at")?;

    Ok(TxRecord {
        id: Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::new_v4()),
        target_id: target_id_str.and_then(|s| Uuid::parse_str(&s).ok()),
        chain_id: chain_id as u64,
        wallet_address: row.try_get("wallet_address")?,
        tx_hash: row.try_get("tx_hash")?,
        nonce: nonce as u64,
        max_fee_wei: row.try_get("max_fee_wei")?,
        priority_fee_wei: row.try_get("priority_fee_wei")?,
        gas_limit: gas_limit as u64,
        gas_used: gas_used.map(|v| v as u64),
        value_wei: row.try_get("value_wei")?,
        status: serde_json::from_str(&status_json)?,
        mev_mode: serde_json::from_str(&mev_json)?,
        minted_token_ids: serde_json::from_str(&tokens_json)?,
        error_message: row.try_get("error_message")?,
        created_at: DateTime::parse_from_rfc3339(&created_str)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
        updated_at: DateTime::parse_from_rfc3339(&updated_str)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mastermint_core::MevMode;

    #[tokio::test]
    async fn target_full_crud_roundtrip() {
        let store = Storage::open_in_memory().await.unwrap();
        let config = MintConfig::minimal(
            8453,
            "0x1111111111111111111111111111111111111111",
            "mint(uint256)",
            "10000000000000000",
        );
        let mut target = MintTarget::new("Base Mint", config).unwrap();
        store.create_target(&target).await.unwrap();

        let fetched = store.get_target(target.id).await.unwrap().unwrap();
        assert_eq!(fetched.label, "Base Mint");
        assert_eq!(fetched.status, TargetStatus::Draft);

        target.label = "Base Mint Updated".to_string();
        target.transition_to(TargetStatus::Armed).unwrap();
        store.update_target(&target).await.unwrap();

        let updated = store.get_target(target.id).await.unwrap().unwrap();
        assert_eq!(updated.label, "Base Mint Updated");
        assert_eq!(updated.status, TargetStatus::Armed);

        assert!(store.delete_target(target.id).await.unwrap());
        assert!(store.get_target(target.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn wallet_rpc_tx_abi_and_settings_persist() {
        let store = Storage::open_in_memory().await.unwrap();

        let meta = StoredWalletMeta {
            address: "0xAbCd000000000000000000000000000000000001".to_string(),
            label: "Sniper #1".to_string(),
            group_name: "snipers".to_string(),
            derivation_path: Some("m/44'/60'/0'/0/0".to_string()),
            created_at: Utc::now(),
        };
        store.upsert_wallet_meta(&meta).await.unwrap();
        let wallets = store.list_wallets().await.unwrap();
        assert_eq!(wallets.len(), 1);
        assert_eq!(
            wallets[0].address,
            "0xabcd000000000000000000000000000000000001"
        );

        let rpc = RpcEndpointProfile {
            id: Uuid::new_v4(),
            chain_id: 8453,
            label: "Base Fast".to_string(),
            http_url: "https://mainnet.base.org".to_string(),
            ws_url: Some("wss://base.publicnode.com".to_string()),
            priority: 1,
            enabled: true,
            last_latency_ms: Some(42),
        };
        store.upsert_rpc(&rpc).await.unwrap();
        assert_eq!(store.list_rpcs(Some(8453)).await.unwrap().len(), 1);

        let tx = TxRecord {
            id: Uuid::new_v4(),
            target_id: None,
            chain_id: 8453,
            wallet_address: meta.address.clone(),
            tx_hash: "0xdeadbeef".to_string(),
            nonce: 5,
            max_fee_wei: "2000000000".to_string(),
            priority_fee_wei: "100000000".to_string(),
            gas_limit: 150_000,
            gas_used: None,
            value_wei: "0".to_string(),
            status: TxStatus::Pending,
            mev_mode: MevMode::Public,
            minted_token_ids: vec![],
            error_message: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store.insert_tx(&tx).await.unwrap();
        store
            .update_tx_status(
                "0xDeAdBeEf",
                TxStatus::Confirmed,
                Some(120_000),
                &["42".to_string()],
                None,
            )
            .await
            .unwrap();
        let fetched_tx = store.get_tx_by_hash("0xDEADBEEF").await.unwrap().unwrap();
        assert_eq!(fetched_tx.tx_hash, "0xdeadbeef");
        assert_eq!(fetched_tx.status, TxStatus::Confirmed);
        assert_eq!(fetched_tx.minted_token_ids, vec!["42".to_string()]);

        store
            .cache_abi(8453, "0x1111111111111111111111111111111111111111", "[]")
            .await
            .unwrap();
        assert_eq!(
            store
                .get_cached_abi(8453, "0x1111111111111111111111111111111111111111")
                .await
                .unwrap()
                .as_deref(),
            Some("[]")
        );

        let mut settings = store.load_settings().await.unwrap();
        settings.default_chain_id = 8453;
        settings.safety.max_fee_gwei = 50;
        store.save_settings(&settings).await.unwrap();
        let loaded = store.load_settings().await.unwrap();
        assert_eq!(loaded.default_chain_id, 8453);
        assert_eq!(loaded.safety.max_fee_gwei, 50);
    }

    #[tokio::test]
    async fn repair_dead_default_rpcs_updates_chains_and_endpoints() {
        let store = Storage::open_in_memory().await.unwrap();
        let mut stale = ChainRegistry::resolve("ethereum").unwrap();
        stale.default_rpc_url = "https://eth.llamarpc.com".to_string();
        store.upsert_chain(&stale).await.unwrap();
        let ep = RpcEndpointProfile {
            id: Uuid::new_v4(),
            chain_id: 1,
            label: "Stale Eth".to_string(),
            http_url: "https://eth.llamarpc.com".to_string(),
            ws_url: None,
            priority: 10,
            enabled: true,
            last_latency_ms: None,
        };
        store.upsert_rpc(&ep).await.unwrap();

        store.repair_dead_default_rpcs().await.unwrap();

        let repaired_chain = store
            .list_chains()
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.slug == "ethereum")
            .unwrap();
        assert_eq!(
            repaired_chain.default_rpc_url,
            "https://ethereum-rpc.publicnode.com"
        );
        let repaired_rpcs = store.list_rpcs(Some(1)).await.unwrap();
        assert_eq!(
            repaired_rpcs[0].http_url,
            "https://ethereum-rpc.publicnode.com"
        );
    }

    #[tokio::test]
    async fn seed_missing_default_chains_adds_new_testnets_and_fixes_explorer() {
        let store = Storage::open_in_memory().await.unwrap();
        // Simulate an older DB that lacked new default testnets and had wrong explorer on 84532.
        store.delete_chain("bnb-testnet").await.unwrap();
        store.delete_chain("polygon-amoy").await.unwrap();
        let mut stale_base_sep = ChainRegistry::resolve("base-sepolia").unwrap();
        stale_base_sep.explorer_url = "https://etherscan.io".to_string();
        store.upsert_chain(&stale_base_sep).await.unwrap();

        store.seed_missing_default_chains().await.unwrap();

        let chains = store.list_chains().await.unwrap();
        assert!(
            chains
                .iter()
                .any(|c| c.slug == "bnb-testnet" && c.chain_id == 97)
        );
        assert!(
            chains
                .iter()
                .any(|c| c.slug == "polygon-amoy" && c.chain_id == 80002)
        );
        let fixed_base_sep = chains.iter().find(|c| c.chain_id == 84532).unwrap();
        assert_eq!(fixed_base_sep.explorer_url, "https://sepolia.basescan.org");
    }
}
