use db_types::ResultSet;

use crate::{
    AuthRequest, AuthResponse, AuthResult, ClientHello, ErrorResponse, ExecuteSql, ExecuteSqlBatch,
    InternalCatalogRequest, InternalCatalogSnapshot, InternalExecuteSql, InternalPrepareResult,
    InternalPrepareSql, InternalReplicateAck, InternalReplicateLog, MessageType, Ping, Pong,
    ResultBatchComplete, ResultChunk, ResultComplete, ResultMeta, ServerHello,
};

#[derive(Debug, Clone, PartialEq)]
pub enum ProtocolMessage {
    ClientHello(ClientHello),
    ServerHello(ServerHello),
    AuthRequest(AuthRequest),
    AuthResponse(AuthResponse),
    AuthResult(AuthResult),
    Ping(Ping),
    Pong(Pong),
    ExecuteSql(ExecuteSql),
    ExecuteSqlBatch(ExecuteSqlBatch),
    InternalExecuteSql(InternalExecuteSql),
    InternalPrepareSql(InternalPrepareSql),
    InternalPrepareResult(InternalPrepareResult),
    InternalCatalogRequest(InternalCatalogRequest),
    InternalCatalogSnapshot(InternalCatalogSnapshot),
    InternalReplicateLog(InternalReplicateLog),
    InternalReplicateAck(InternalReplicateAck),
    ResultMeta(ResultMeta),
    ResultChunk(ResultChunk),
    ResultComplete(ResultComplete),
    ResultBatchComplete(ResultBatchComplete),
    Error(ErrorResponse),
}

impl ProtocolMessage {
    pub fn message_type(&self) -> MessageType {
        match self {
            Self::ClientHello(_) => MessageType::ClientHello,
            Self::ServerHello(_) => MessageType::ServerHello,
            Self::AuthRequest(_) => MessageType::AuthRequest,
            Self::AuthResponse(_) => MessageType::AuthResponse,
            Self::AuthResult(_) => MessageType::AuthResult,
            Self::Ping(_) => MessageType::Ping,
            Self::Pong(_) => MessageType::Pong,
            Self::ExecuteSql(_) => MessageType::ExecuteSql,
            Self::ExecuteSqlBatch(_) => MessageType::ExecuteSqlBatch,
            Self::InternalExecuteSql(_) => MessageType::InternalExecuteSql,
            Self::InternalPrepareSql(_) => MessageType::InternalPrepareSql,
            Self::InternalPrepareResult(_) => MessageType::InternalPrepareResult,
            Self::InternalCatalogRequest(_) => MessageType::InternalCatalogRequest,
            Self::InternalCatalogSnapshot(_) => MessageType::InternalCatalogSnapshot,
            Self::InternalReplicateLog(_) => MessageType::InternalReplicateLog,
            Self::InternalReplicateAck(_) => MessageType::InternalReplicateAck,
            Self::ResultMeta(_) => MessageType::ResultMeta,
            Self::ResultChunk(_) => MessageType::ResultChunk,
            Self::ResultComplete(_) => MessageType::ResultComplete,
            Self::ResultBatchComplete(_) => MessageType::ResultBatchComplete,
            Self::Error(_) => MessageType::Error,
        }
    }

    pub fn into_result_set(
        meta: ResultMeta,
        chunk: ResultChunk,
        complete: ResultComplete,
    ) -> ResultSet {
        ResultSet { columns: meta.columns, rows: chunk.rows, affected_rows: complete.affected_rows }
    }
}
