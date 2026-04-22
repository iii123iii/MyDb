use std::fmt::{Display, Formatter};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, DbError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorKind {
    Io,
    Protocol,
    Authentication,
    InvalidState,
    InvalidInput,
    Query,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbError {
    pub kind: ErrorKind,
    pub message: String,
}

impl DbError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Io, message)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Protocol, message)
    }

    pub fn authentication(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Authentication, message)
    }

    pub fn invalid_state(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidState, message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, message)
    }

    pub fn query(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Query, message)
    }
}

impl Display for DbError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for DbError {}

impl From<std::io::Error> for DbError {
    fn from(value: std::io::Error) -> Self {
        Self::io(value.to_string())
    }
}

pub type RequestId = [u8; 16];
pub type SessionId = [u8; 16];

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn next_identifier() -> [u8; 16] {
    let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed).to_be_bytes();
    let nanos =
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_be_bytes();

    let mut id = [0_u8; 16];
    id[..8].copy_from_slice(&counter);
    id[8..].copy_from_slice(&nanos[8..]);
    id
}

pub fn simple_checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0_u32, |acc, byte| acc.wrapping_mul(16777619) ^ u32::from(*byte))
}
