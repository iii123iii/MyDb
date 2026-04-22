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
