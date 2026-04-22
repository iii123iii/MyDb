use std::fs;
use std::io::BufReader;
use std::sync::Arc;

use db_common::{DbError, Result};
use db_config::{TlsConfig, TlsMode};
use rustls::ServerConfig as RustlsServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

pub(crate) fn tls_acceptor_for(config: &TlsConfig) -> Result<Option<TlsAcceptor>> {
    if config.mode != TlsMode::Require {
        return Ok(None);
    }

    let cert_path = config
        .cert_path
        .as_deref()
        .ok_or_else(|| DbError::invalid_input("TLS requires DB_TLS_CERT_PATH"))?;
    let key_path = config
        .key_path
        .as_deref()
        .ok_or_else(|| DbError::invalid_input("TLS requires DB_TLS_KEY_PATH"))?;

    let certs = load_certificates(cert_path)?;
    let key = load_private_key(key_path)?;
    let server_config = RustlsServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| DbError::invalid_input(format!("invalid TLS certificate/key: {error}")))?;
    Ok(Some(TlsAcceptor::from(Arc::new(server_config))))
}

fn load_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| {
            DbError::invalid_input(format!("failed to read TLS certificate {path}: {error}"))
        })?;
    if certs.is_empty() {
        return Err(DbError::invalid_input(format!(
            "TLS certificate file {path} did not contain any certificates"
        )));
    }
    Ok(certs)
}

fn load_private_key(path: &str) -> Result<PrivateKeyDer<'static>> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    loop {
        let Some(item) = rustls_pemfile::read_one(&mut reader).map_err(|error| {
            DbError::invalid_input(format!("failed to read TLS key {path}: {error}"))
        })?
        else {
            return Err(DbError::invalid_input(format!(
                "TLS key file {path} did not contain a supported private key"
            )));
        };

        match item {
            rustls_pemfile::Item::Pkcs1Key(key) => return Ok(PrivateKeyDer::Pkcs1(key)),
            rustls_pemfile::Item::Pkcs8Key(key) => return Ok(PrivateKeyDer::Pkcs8(key)),
            rustls_pemfile::Item::Sec1Key(key) => return Ok(PrivateKeyDer::Sec1(key)),
            _ => {}
        }
    }
}
