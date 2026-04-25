use db_common::SessionId;
use db_types::{ColumnSchema, Row, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub client_name: String,
    pub protocol_major: u16,
    pub protocol_minor: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub server_name: String,
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthResponse {
    pub accepted: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthResult {
    pub ready: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ping {
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pong {
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteSql {
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteSqlBatch {
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareSql {
    pub name: Option<String>,
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrepareSqlResult {
    pub statement_id: u64,
    pub parameters: Vec<ColumnSchema>,
    pub result_columns: Vec<ColumnSchema>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutePrepared {
    pub statement_id: u64,
    pub params: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosePrepared {
    pub statement_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalExecuteSql {
    pub sql: String,
    pub distributed_txn_id: Option<[u8; 16]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalPrepareSql {
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalPrepareResult {
    pub accepted: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalCatalogRequest;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalCatalogSnapshot {
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalReplicateLog {
    pub table: String,
    pub leader_id: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalReplicateAck {
    pub accepted: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultMeta {
    pub columns: Vec<ColumnSchema>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultChunk {
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultComplete {
    pub affected_rows: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultBatchComplete {
    pub result_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorResponse {
    pub code: u32,
    pub retryable: bool,
    pub message: String,
}
