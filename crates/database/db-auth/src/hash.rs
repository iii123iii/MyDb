use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use db_common::{DbError, Result};

pub(crate) const PBKDF2_PREFIX: &str = "pbkdf2_sha256";
pub(crate) const DEFAULT_ITERATIONS: u32 = 600_000;
pub(crate) const HASH_LEN: usize = 32;

#[derive(Clone)]
pub(crate) enum PasswordVerifier {
    Plaintext(String),
    Pbkdf2 { iterations: u32, salt: Vec<u8>, hash: Vec<u8> },
}

impl PasswordVerifier {
    pub(crate) fn verify(&self, password: &str) -> Result<bool> {
        Ok(match self {
            Self::Plaintext(expected) => {
                expected.as_bytes().ct_eq(password.as_bytes()).unwrap_u8() == 1
            }
            Self::Pbkdf2 { iterations, salt, hash } => {
                let mut candidate = vec![0_u8; hash.len()];
                pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, *iterations, &mut candidate);
                candidate.ct_eq(hash).unwrap_u8() == 1
            }
        })
    }
}

pub(crate) fn parse_password_hash(value: &str) -> Result<PasswordVerifier> {
    let mut parts = value.split('$');
    let algorithm =
        parts.next().ok_or_else(|| DbError::invalid_input("password hash is missing algorithm"))?;
    if algorithm != PBKDF2_PREFIX {
        return Err(DbError::invalid_input("unsupported password hash algorithm"));
    }
    let iterations = parts
        .next()
        .ok_or_else(|| DbError::invalid_input("password hash is missing iterations"))?
        .parse::<u32>()
        .map_err(|_| DbError::invalid_input("password hash iterations are invalid"))?;
    let salt = BASE64
        .decode(
            parts.next().ok_or_else(|| DbError::invalid_input("password hash is missing salt"))?,
        )
        .map_err(|_| DbError::invalid_input("password hash salt is invalid base64"))?;
    let hash = BASE64
        .decode(
            parts
                .next()
                .ok_or_else(|| DbError::invalid_input("password hash is missing digest"))?,
        )
        .map_err(|_| DbError::invalid_input("password hash digest is invalid base64"))?;
    if parts.next().is_some() || hash.is_empty() {
        return Err(DbError::invalid_input("password hash format is invalid"));
    }
    Ok(PasswordVerifier::Pbkdf2 { iterations, salt, hash })
}
