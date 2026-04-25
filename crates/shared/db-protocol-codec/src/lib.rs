use db_common::{DbError, Result, SessionId, simple_checksum};
use db_protocol::{
    AuthRequest, AuthResponse, AuthResult, ClientHello, ClosePrepared, ErrorResponse,
    ExecutePrepared, ExecuteSql, ExecuteSqlBatch, FrameHeader, InternalCatalogRequest,
    InternalCatalogSnapshot, InternalExecuteSql, InternalPrepareResult, InternalPrepareSql,
    InternalReplicateAck, InternalReplicateLog, MessageType, PROTOCOL_MAGIC,
    PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR, Ping, Pong, PrepareSql, PrepareSqlResult,
    ProtocolMessage, ResultBatchComplete, ResultChunk, ResultComplete, ResultMeta, ServerHello,
};
use db_types::{ColumnSchema, ColumnType, Row, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const HEADER_LENGTH: u32 = 60;
pub const MAX_BODY_SIZE: usize = 1024 * 1024;

include!("frame.rs");
include!("encode.rs");
include!("decode.rs");
include!("primitives.rs");
include!("cursor.rs");
