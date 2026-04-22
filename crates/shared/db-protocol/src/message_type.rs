#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum MessageType {
    ClientHello = 1,
    ServerHello = 2,
    AuthRequest = 3,
    AuthResponse = 4,
    AuthResult = 5,
    Ping = 6,
    Pong = 7,
    ExecuteSql = 8,
    ResultMeta = 9,
    ResultChunk = 10,
    ResultComplete = 11,
    Error = 12,
    InternalExecuteSql = 13,
    InternalPrepareSql = 14,
    InternalPrepareResult = 15,
    InternalCatalogRequest = 16,
    InternalCatalogSnapshot = 17,
    InternalReplicateLog = 18,
    InternalReplicateAck = 19,
    ExecuteSqlBatch = 20,
    ResultBatchComplete = 21,
}

impl MessageType {
    pub fn from_raw(value: u16) -> Option<Self> {
        Some(match value {
            1 => Self::ClientHello,
            2 => Self::ServerHello,
            3 => Self::AuthRequest,
            4 => Self::AuthResponse,
            5 => Self::AuthResult,
            6 => Self::Ping,
            7 => Self::Pong,
            8 => Self::ExecuteSql,
            9 => Self::ResultMeta,
            10 => Self::ResultChunk,
            11 => Self::ResultComplete,
            12 => Self::Error,
            13 => Self::InternalExecuteSql,
            14 => Self::InternalPrepareSql,
            15 => Self::InternalPrepareResult,
            16 => Self::InternalCatalogRequest,
            17 => Self::InternalCatalogSnapshot,
            18 => Self::InternalReplicateLog,
            19 => Self::InternalReplicateAck,
            20 => Self::ExecuteSqlBatch,
            21 => Self::ResultBatchComplete,
            _ => return None,
        })
    }
}
