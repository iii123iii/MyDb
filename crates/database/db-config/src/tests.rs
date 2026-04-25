use crate::{NodeConfig, TlsMode};

#[test]
fn tls_mode_uses_explicit_mode_before_legacy_bool() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_TLS_MODE" => Some("disabled".to_string()),
        "DB_TLS_ENABLED" => Some("true".to_string()),
        _ => None,
    });

    assert_eq!(config.tls.mode, TlsMode::Disabled);
}

#[test]
fn validate_rejects_tls_scaffolding_until_transport_exists() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_TLS_MODE" => Some("require".to_string()),
        _ => None,
    });

    let error = config.validate().expect_err("tls should be rejected");
    assert!(error.message.contains("requires both DB_TLS_CERT_PATH and DB_TLS_KEY_PATH"));
}

#[test]
fn validate_rejects_public_bind_without_tls_transport() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_BIND_ADDR" => Some("0.0.0.0:4400".to_string()),
        _ => None,
    });

    let error = config.validate().expect_err("public bind should be rejected");
    assert!(error.message.contains("public bind requires TLS"));
}

#[test]
fn validate_accepts_tls_with_cert_and_key() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_BIND_ADDR" => Some("0.0.0.0:4400".to_string()),
        "DB_USERNAME" => Some("tls-user".to_string()),
        "DB_PASSWORD" => Some("tls-password".to_string()),
        "DB_TLS_MODE" => Some("require".to_string()),
        "DB_TLS_CERT_PATH" => Some("server.crt".to_string()),
        "DB_TLS_KEY_PATH" => Some("server.key".to_string()),
        _ => None,
    });

    config.validate().expect("tls config should validate");
}

#[test]
fn supports_password_hash_config() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_PASSWORD_HASH" => Some("pbkdf2_sha256$1$c2FsdA==$aGFzaA==".to_string()),
        "DB_PASSWORD" => Some("admin".to_string()),
        _ => None,
    });
    assert!(config.password_hash.is_some());
}

#[test]
fn parses_maintenance_config_with_defaults_and_overrides() {
    let defaults = NodeConfig::from_env_values(|_| None);
    assert!(defaults.maintenance.enabled);
    assert_eq!(defaults.maintenance.checkpoint_max_wal_bytes, 268_435_456);

    let config = NodeConfig::from_env_values(|key| match key {
        "DB_MAINTENANCE_ENABLED" => Some("false".to_string()),
        "DB_CHECKPOINT_INTERVAL_SECS" => Some("5".to_string()),
        "DB_CHECKPOINT_WAL_BYTES" => Some("1024".to_string()),
        "DB_CHECKPOINT_MAX_WAL_BYTES" => Some("2048".to_string()),
        "DB_MAINTENANCE_WORK_BUDGET_ROWS" => Some("13".to_string()),
        "DB_WAL_OVERSIZE_POLICY" => Some("force".to_string()),
        "DB_VACUUM_INTERVAL_SECS" => Some("7".to_string()),
        "DB_VACUUM_MIN_DEAD_ROWS" => Some("9".to_string()),
        _ => None,
    });
    assert!(!config.maintenance.enabled);
    assert_eq!(config.maintenance.checkpoint_interval_secs, 5);
    assert_eq!(config.maintenance.checkpoint_wal_bytes, 1024);
    assert_eq!(config.maintenance.checkpoint_max_wal_bytes, 2048);
    assert_eq!(config.maintenance.maintenance_work_budget_rows, 13);
    assert_eq!(config.maintenance.wal_oversize_policy, crate::WalOversizePolicy::Force);
    assert_eq!(config.maintenance.vacuum_interval_secs, 7);
    assert_eq!(config.maintenance.vacuum_min_dead_rows, 9);
}

#[test]
fn parses_index_storage_config() {
    let defaults = NodeConfig::from_env_values(|_| None);
    assert_eq!(defaults.storage.index_durability, crate::IndexDurabilityMode::Snapshot);
    assert_eq!(defaults.storage.index_checkpoint_interval_secs, 60);
    assert_eq!(defaults.storage.index_max_replay_bytes, 268_435_456);

    let config = NodeConfig::from_env_values(|key| match key {
        "DB_INDEX_DURABILITY" => Some("memory".to_string()),
        "DB_INDEX_DIR" => Some("custom-indexes".to_string()),
        "DB_INDEX_CHECKPOINT_INTERVAL_SECS" => Some("11".to_string()),
        "DB_INDEX_MAX_REPLAY_BYTES" => Some("22".to_string()),
        _ => None,
    });
    assert_eq!(config.storage.index_durability, crate::IndexDurabilityMode::Memory);
    assert_eq!(config.storage.index_dir.as_deref(), Some("custom-indexes"));
    assert_eq!(config.storage.index_checkpoint_interval_secs, 11);
    assert_eq!(config.storage.index_max_replay_bytes, 22);
}

#[test]
fn validates_tls_client_auth_requires_ca() {
    let config = NodeConfig::from_env_values(|key| match key {
        "DB_TLS_MODE" => Some("require".to_string()),
        "DB_TLS_CERT_PATH" => Some("server.crt".to_string()),
        "DB_TLS_KEY_PATH" => Some("server.key".to_string()),
        "DB_TLS_CLIENT_AUTH" => Some("require".to_string()),
        _ => None,
    });

    let error = config.validate().expect_err("client auth should require CA path");
    assert!(error.message.contains("DB_TLS_CA_CERT_PATH"));
}
