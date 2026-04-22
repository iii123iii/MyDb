use std::fs;
use std::io::BufReader;

use db_common::{DbError, Result};
use rustls::ClientConfig as RustlsClientConfig;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;

use crate::ClientTlsConfig;

pub(crate) fn client_tls_config(config: &ClientTlsConfig) -> Result<RustlsClientConfig> {
    let certs = load_certificates(&config.ca_cert_path)?;
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots.add(cert).map_err(|error| {
            DbError::invalid_input(format!("invalid TLS CA certificate: {error}"))
        })?;
    }
    Ok(RustlsClientConfig::builder().with_root_certificates(roots).with_no_client_auth())
}

fn load_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| {
            DbError::invalid_input(format!("failed to read TLS CA certificate {path}: {error}"))
        })?;
    if certs.is_empty() {
        return Err(DbError::invalid_input(format!(
            "TLS CA certificate file {path} did not contain any certificates"
        )));
    }
    Ok(certs)
}

pub(crate) fn host_from_addr(addr: &str) -> String {
    if let Some(rest) = addr.strip_prefix('[')
        && let Some((host, _)) = rest.split_once(']')
    {
        return host.to_string();
    }

    addr.rsplit_once(':').map_or_else(|| addr.to_string(), |(host, _)| host.to_string())
}
