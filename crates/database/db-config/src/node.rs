use std::collections::HashMap;

use db_common::{DbError, Result};

use crate::{TlsConfig, TlsMode};

#[derive(Clone)]
pub struct NodeConfig {
    pub node_id: u64,
    pub bind_addr: String,
    pub server_name: String,
    pub username: String,
    pub password: String,
    pub password_hash: Option<String>,
    pub data_dir: String,
    pub tls: TlsConfig,
    pub maintenance: MaintenanceConfig,
    pub storage: StorageConfig,
    pub metrics_addr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaintenanceConfig {
    pub enabled: bool,
    pub checkpoint_interval_secs: u64,
    pub checkpoint_wal_bytes: u64,
    pub checkpoint_max_wal_bytes: u64,
    pub maintenance_work_budget_rows: usize,
    pub wal_oversize_policy: WalOversizePolicy,
    pub vacuum_interval_secs: u64,
    pub vacuum_min_dead_rows: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageConfig {
    pub index_durability: IndexDurabilityMode,
    pub index_dir: Option<String>,
    pub index_checkpoint_interval_secs: u64,
    pub index_max_replay_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexDurabilityMode {
    Snapshot,
    Memory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalOversizePolicy {
    Skip,
    Warn,
    Force,
}

impl NodeConfig {
    pub fn from_env() -> Self {
        Self::from_env_values(|key| std::env::var(key).ok())
    }

    pub fn from_env_values<F>(mut get: F) -> Self
    where
        F: FnMut(&str) -> Option<String>,
    {
        Self {
            bind_addr: get("DB_BIND_ADDR").unwrap_or_else(|| "127.0.0.1:4400".to_string()),
            node_id: get("DB_NODE_ID").and_then(|value| value.parse().ok()).unwrap_or(1),
            server_name: get("DB_SERVER_NAME").unwrap_or_else(|| "db-node".to_string()),
            username: get("DB_USERNAME").unwrap_or_else(|| "admin".to_string()),
            password: get("DB_PASSWORD").unwrap_or_else(|| "admin".to_string()),
            password_hash: get("DB_PASSWORD_HASH"),
            data_dir: get("DB_DATA_DIR").unwrap_or_else(|| "./data".to_string()),
            tls: TlsConfig {
                mode: TlsMode::from_env_values(get("DB_TLS_MODE"), get("DB_TLS_ENABLED")),
                cert_path: get("DB_TLS_CERT_PATH"),
                key_path: get("DB_TLS_KEY_PATH"),
                ca_cert_path: get("DB_TLS_CA_CERT_PATH"),
                client_auth: crate::TlsClientAuthMode::from_env_value(get("DB_TLS_CLIENT_AUTH")),
                cert_reload_interval_secs: parse_u64(get("DB_TLS_CERT_RELOAD_INTERVAL_SECS"), 300),
            },
            metrics_addr: get("DB_METRICS_ADDR"),
            storage: StorageConfig {
                index_durability: parse_index_durability(get("DB_INDEX_DURABILITY")),
                index_dir: get("DB_INDEX_DIR"),
                index_checkpoint_interval_secs: parse_u64(
                    get("DB_INDEX_CHECKPOINT_INTERVAL_SECS"),
                    60,
                ),
                index_max_replay_bytes: parse_u64(get("DB_INDEX_MAX_REPLAY_BYTES"), 268_435_456),
            },
            maintenance: MaintenanceConfig {
                enabled: parse_bool(get("DB_MAINTENANCE_ENABLED")).unwrap_or(true),
                checkpoint_interval_secs: parse_u64(get("DB_CHECKPOINT_INTERVAL_SECS"), 60),
                checkpoint_wal_bytes: parse_u64(get("DB_CHECKPOINT_WAL_BYTES"), 16_777_216),
                checkpoint_max_wal_bytes: parse_u64(
                    get("DB_CHECKPOINT_MAX_WAL_BYTES"),
                    268_435_456,
                ),
                maintenance_work_budget_rows: parse_usize(
                    get("DB_MAINTENANCE_WORK_BUDGET_ROWS"),
                    10_000,
                ),
                wal_oversize_policy: parse_wal_oversize_policy(get("DB_WAL_OVERSIZE_POLICY")),
                vacuum_interval_secs: parse_u64(get("DB_VACUUM_INTERVAL_SECS"), 60),
                vacuum_min_dead_rows: parse_usize(get("DB_VACUUM_MIN_DEAD_ROWS"), 1000),
            },
        }
    }

    pub fn validate(&self) -> Result<()> {
        let public_bind =
            !self.bind_addr.starts_with("127.0.0.1:") && !self.bind_addr.starts_with("localhost:");
        if self.tls.mode == TlsMode::Require
            && (self.tls.cert_path.is_none() || self.tls.key_path.is_none())
        {
            return Err(DbError::invalid_input(
                "TLS requires both DB_TLS_CERT_PATH and DB_TLS_KEY_PATH",
            ));
        }
        if self.tls.mode == TlsMode::Disabled
            && (self.tls.cert_path.is_some()
                || self.tls.key_path.is_some()
                || self.tls.ca_cert_path.is_some())
        {
            return Err(DbError::invalid_input(
                "TLS certificate paths require DB_TLS_MODE=require",
            ));
        }
        if self.tls.client_auth != crate::TlsClientAuthMode::Disabled
            && self.tls.ca_cert_path.is_none()
        {
            return Err(DbError::invalid_input("TLS client auth requires DB_TLS_CA_CERT_PATH"));
        }
        if public_bind && self.tls.mode != TlsMode::Require {
            return Err(DbError::invalid_input("public bind requires TLS"));
        }
        if self.username == "admin"
            && self.password_hash.is_none()
            && self.password == "admin"
            && self.bind_addr != "127.0.0.1:4400"
        {
            return Err(DbError::invalid_input(
                "non-default local deployments should not use default credentials",
            ));
        }
        if self.password_hash.is_some()
            && self.password == "admin"
            && self.bind_addr == "127.0.0.1:4400"
        {
            return Ok(());
        }
        if let Some(addr) = &self.metrics_addr
            && !addr.starts_with("127.0.0.1:")
            && !addr.starts_with("localhost:")
        {
            return Err(DbError::invalid_input("metrics bind must be localhost-only"));
        }
        Ok(())
    }

    pub fn cluster_nodes(&self) -> Result<HashMap<u64, String>> {
        let raw = std::env::var("DB_CLUSTER_NODES").unwrap_or_default();
        parse_cluster_nodes(&raw)
    }

    pub fn tls_status(&self) -> &'static str {
        match self.tls.mode {
            TlsMode::Disabled => "disabled",
            TlsMode::Require => "enabled",
        }
    }
}

impl std::fmt::Debug for NodeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeConfig")
            .field("bind_addr", &self.bind_addr)
            .field("node_id", &self.node_id)
            .field("server_name", &self.server_name)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("password_hash", &self.password_hash.as_ref().map(|_| "<redacted>"))
            .field("data_dir", &self.data_dir)
            .field("tls_mode", &self.tls.mode)
            .field("tls_cert_path", &self.tls.cert_path)
            .field("tls_key_path", &self.tls.key_path.as_ref().map(|_| "<redacted>"))
            .field("tls_ca_cert_path", &self.tls.ca_cert_path)
            .field("tls_client_auth", &self.tls.client_auth)
            .field("maintenance", &self.maintenance)
            .field("storage", &self.storage)
            .field("metrics_addr", &self.metrics_addr)
            .finish()
    }
}

fn parse_bool(value: Option<String>) -> Option<bool> {
    match value?.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_u64(value: Option<String>, default: u64) -> u64 {
    value.and_then(|value| value.parse().ok()).unwrap_or(default)
}

fn parse_usize(value: Option<String>, default: usize) -> usize {
    value.and_then(|value| value.parse().ok()).unwrap_or(default)
}

fn parse_wal_oversize_policy(value: Option<String>) -> WalOversizePolicy {
    match value.as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("force") => WalOversizePolicy::Force,
        Some("warn") => WalOversizePolicy::Warn,
        _ => WalOversizePolicy::Skip,
    }
}

fn parse_index_durability(value: Option<String>) -> IndexDurabilityMode {
    match value.as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("memory") | Some("off") | Some("disabled") => IndexDurabilityMode::Memory,
        _ => IndexDurabilityMode::Snapshot,
    }
}

fn parse_cluster_nodes(raw: &str) -> Result<HashMap<u64, String>> {
    let mut nodes = HashMap::new();
    if raw.trim().is_empty() {
        return Ok(nodes);
    }
    for entry in raw.split(',').map(str::trim).filter(|entry| !entry.is_empty()) {
        let (id, addr) = entry.split_once('=').ok_or_else(|| {
            DbError::invalid_input("DB_CLUSTER_NODES entries must use id=addr format")
        })?;
        let id = id
            .trim()
            .parse::<u64>()
            .map_err(|_| DbError::invalid_input(format!("invalid cluster node id '{id}'")))?;
        nodes.insert(id, addr.trim().to_string());
    }
    Ok(nodes)
}
