use db_client_rust::{ColumnSchema, ColumnType, ResultSet, Row, Value};
use db_config::TlsMode;

use crate::cli::{Command, parse_cli_args, parse_tls_mode};
use crate::render::render_result_set;

#[test]
fn shell_command_parses_execute_mode() {
    let command = parse_cli_args([
        "shell".to_string(),
        "--addr".to_string(),
        "127.0.0.1:4401".to_string(),
        "--execute".to_string(),
        "SELECT * FROM users;".to_string(),
    ])
    .expect("parse shell command");

    match command {
        Command::Shell(config) => {
            assert_eq!(config.addr, "127.0.0.1:4401");
            assert_eq!(config.execute.as_deref(), Some("SELECT * FROM users;"));
        }
        Command::Serve => panic!("expected shell command"),
    }
}

#[test]
fn tls_mode_parser_rejects_invalid_values() {
    let error = parse_tls_mode(Some("maybe".to_string()), None).expect_err("invalid tls mode");
    assert!(error.to_string().contains("invalid TLS mode"));
}

#[test]
fn result_set_renderer_builds_ascii_table() {
    let rendered = render_result_set(&ResultSet {
        columns: vec![
            ColumnSchema {
                name: "id".to_string(),
                column_type: ColumnType::Integer,
                nullable: false,
            },
            ColumnSchema {
                name: "name".to_string(),
                column_type: ColumnType::Text,
                nullable: false,
            },
        ],
        rows: vec![Row { values: vec![Value::Integer(7), Value::Text("alice".to_string())] }],
        affected_rows: 0,
    });

    assert!(rendered.contains("| id | name  |"));
    assert!(rendered.contains("| 7  | alice |"));
}

#[test]
fn tls_bool_fallback_still_works() {
    let mode = parse_tls_mode(None, Some("true".to_string())).expect("parse bool fallback");
    assert_eq!(mode, TlsMode::Require);
}

#[test]
fn shell_command_parses_tls_options() {
    let command = parse_cli_args([
        "shell".to_string(),
        "--tls-mode".to_string(),
        "require".to_string(),
        "--tls-ca-cert-path".to_string(),
        "ca.pem".to_string(),
        "--tls-server-name".to_string(),
        "db.local".to_string(),
    ])
    .expect("parse shell tls flags");

    match command {
        Command::Shell(config) => {
            assert_eq!(config.tls_mode, TlsMode::Require);
            assert_eq!(config.tls_ca_cert_path.as_deref(), Some("ca.pem"));
            assert_eq!(config.tls_server_name.as_deref(), Some("db.local"));
        }
        Command::Serve => panic!("expected shell command"),
    }
}
