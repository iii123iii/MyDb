use base64::Engine;
use subtle::ConstantTimeEq;

use db_common::{DbError, Result};

use crate::hash::{
    DEFAULT_ITERATIONS, HASH_LEN, PBKDF2_PREFIX, PasswordVerifier, parse_password_hash,
};

#[derive(Clone)]
pub struct Authenticator {
    username: String,
    verifier: PasswordVerifier,
}

impl std::fmt::Debug for Authenticator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authenticator")
            .field("username", &self.username)
            .field("verifier", &"<redacted>")
            .finish()
    }
}

impl Authenticator {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self { username: username.into(), verifier: PasswordVerifier::Plaintext(password.into()) }
    }

    pub fn with_password_hash(
        username: impl Into<String>,
        password_hash: impl AsRef<str>,
    ) -> Result<Self> {
        Ok(Self {
            username: username.into(),
            verifier: parse_password_hash(password_hash.as_ref())?,
        })
    }

    pub fn hash_password(password: &str, salt: &[u8]) -> String {
        let mut output = [0_u8; HASH_LEN];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(
            password.as_bytes(),
            salt,
            DEFAULT_ITERATIONS,
            &mut output,
        );
        format!(
            "{PBKDF2_PREFIX}${DEFAULT_ITERATIONS}${}${}",
            base64::engine::general_purpose::STANDARD.encode(salt),
            base64::engine::general_purpose::STANDARD.encode(output)
        )
    }

    pub fn authenticate(&self, username: &str, password: &str) -> Result<()> {
        if self.username.as_bytes().ct_eq(username.as_bytes()).unwrap_u8() != 1 {
            return Err(DbError::authentication("invalid credentials"));
        }
        if self.verifier.verify(password)? {
            Ok(())
        } else {
            Err(DbError::authentication("invalid credentials"))
        }
    }
}
