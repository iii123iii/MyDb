use std::io;

use db_config::TlsMode;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Serve,
    Shell(ShellConfig),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShellConfig {
    pub(crate) addr: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) execute: Option<String>,
    pub(crate) tls_mode: TlsMode,
    pub(crate) tls_ca_cert_path: Option<String>,
    pub(crate) tls_server_name: Option<String>,
}

impl ShellConfig {
    pub(crate) fn validate(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.tls_mode == TlsMode::Require && self.tls_ca_cert_path.is_none() {
            return Err(cli_error(
                "TLS requires --tls-ca-cert-path or DB_TLS_CA_CERT_PATH for server verification",
            ));
        }
        if self.tls_mode == TlsMode::Disabled
            && (self.tls_ca_cert_path.is_some() || self.tls_server_name.is_some())
        {
            return Err(cli_error("TLS-specific shell options require --tls-mode require"));
        }
        Ok(())
    }
}

pub(crate) fn parse_cli_args(
    args: impl IntoIterator<Item = String>,
) -> Result<Command, Box<dyn std::error::Error>> {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        None => Ok(Command::Serve),
        Some("serve") => Ok(Command::Serve),
        Some("shell") => Ok(Command::Shell(parse_shell_args(args)?)),
        Some("--help") | Some("-h") => {
            print_usage();
            std::process::exit(0);
        }
        Some(other) => Err(cli_error(format!("unknown command: {other}"))),
    }
}

fn parse_shell_args(
    args: impl IntoIterator<Item = String>,
) -> Result<ShellConfig, Box<dyn std::error::Error>> {
    let mut config = ShellConfig {
        addr: std::env::var("DB_SHELL_ADDR").unwrap_or_else(|_| "127.0.0.1:4400".to_string()),
        username: std::env::var("DB_USERNAME").unwrap_or_else(|_| "admin".to_string()),
        password: std::env::var("DB_PASSWORD").unwrap_or_else(|_| "admin".to_string()),
        execute: None,
        tls_mode: parse_tls_mode(
            std::env::var("DB_TLS_MODE").ok(),
            std::env::var("DB_TLS_ENABLED").ok(),
        )?,
        tls_ca_cert_path: std::env::var("DB_TLS_CA_CERT_PATH").ok(),
        tls_server_name: std::env::var("DB_TLS_SERVER_NAME").ok(),
    };

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            "--addr" => config.addr = next_arg_value(&mut args, "--addr")?,
            "--username" => config.username = next_arg_value(&mut args, "--username")?,
            "--password" => config.password = next_arg_value(&mut args, "--password")?,
            "--execute" | "-e" => config.execute = Some(next_arg_value(&mut args, "--execute")?),
            "--tls-mode" => {
                config.tls_mode =
                    parse_tls_mode(Some(next_arg_value(&mut args, "--tls-mode")?), None)?
            }
            "--tls-ca-cert-path" => {
                config.tls_ca_cert_path = Some(next_arg_value(&mut args, "--tls-ca-cert-path")?)
            }
            "--tls-server-name" => {
                config.tls_server_name = Some(next_arg_value(&mut args, "--tls-server-name")?)
            }
            other => return Err(cli_error(format!("unknown shell flag: {other}"))),
        }
    }

    Ok(config)
}

fn next_arg_value(
    args: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    args.next().ok_or_else(|| cli_error(format!("missing value for {flag}")))
}

pub(crate) fn parse_tls_mode(
    mode: Option<String>,
    enabled: Option<String>,
) -> Result<TlsMode, Box<dyn std::error::Error>> {
    if let Some(mode) = mode {
        return match mode.trim().to_ascii_lowercase().as_str() {
            "disabled" | "off" | "false" | "0" => Ok(TlsMode::Disabled),
            "require" | "required" | "on" | "true" | "1" => Ok(TlsMode::Require),
            other => Err(cli_error(format!("invalid TLS mode: {other}"))),
        };
    }

    match enabled {
        Some(value) if value == "1" || value.eq_ignore_ascii_case("true") => Ok(TlsMode::Require),
        Some(value) if value == "0" || value.eq_ignore_ascii_case("false") => Ok(TlsMode::Disabled),
        Some(value) => Err(cli_error(format!("invalid DB_TLS_ENABLED value: {value}"))),
        None => Ok(TlsMode::Disabled),
    }
}

fn cli_error(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  db-node serve");
    eprintln!(
        "  db-node shell [--addr HOST:PORT] [--username USER] [--password PASS] [--execute SQL]"
    );
    eprintln!(
        "  db-node shell [--tls-mode disabled|require] [--tls-ca-cert-path PATH] [--tls-server-name NAME]"
    );
}
