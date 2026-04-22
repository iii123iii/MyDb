use crate::Authenticator;

#[test]
fn authenticates_plaintext_passwords() {
    let auth = Authenticator::new("admin", "secret");
    assert!(auth.authenticate("admin", "secret").is_ok());
    assert!(auth.authenticate("admin", "wrong").is_err());
}

#[test]
fn authenticates_hashed_passwords() {
    let salt = b"db-test-salt";
    let hash = Authenticator::hash_password("secret", salt);
    let auth = Authenticator::with_password_hash("admin", &hash).expect("build auth");
    assert!(auth.authenticate("admin", "secret").is_ok());
    assert!(auth.authenticate("admin", "wrong").is_err());
}
