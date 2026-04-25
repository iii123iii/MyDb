use std::collections::HashMap;
use std::sync::Arc;

use db_auth::Authenticator;
use db_common::{DbError, Result, next_identifier};
use db_coordinator::DatabaseCoordinator;
use db_protocol::{
    AuthResponse, AuthResult, ClientHello, ClosePrepared, ExecutePrepared, ExecuteSql,
    ExecuteSqlBatch, InternalCatalogRequest, InternalCatalogSnapshot, InternalExecuteSql,
    InternalPrepareResult, InternalPrepareSql, InternalReplicateAck, InternalReplicateLog,
    PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR, Ping, Pong, PrepareSql, PrepareSqlResult,
    ProtocolMessage, ResultBatchComplete, ResultChunk, ResultComplete, ResultMeta, ServerHello,
};
use db_protocol_codec::{MAX_BODY_SIZE, encode_message, read_frame};
use db_sql_parser::Statement;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

use crate::server::ServerConfig;
use crate::wire::{write_message, write_protocol_error};

include!("connection.rs");
include!("prepared.rs");
include!("handshake.rs");

#[cfg(test)]
mod tests {
    use db_protocol::MessageType;
    use db_protocol_codec::read_frame;
    use db_types::{ColumnSchema, ColumnType, ResultSet, Row, Value};
    use tokio::io::duplex;

    use super::write_result_set;

    #[tokio::test]
    async fn oversized_single_result_row_returns_error_frame() {
        let (mut server, mut client) = duplex(8 * 1024);
        let request_id = [1_u8; 16];
        let session_id = [2_u8; 16];
        let result = ResultSet {
            columns: vec![ColumnSchema {
                name: "payload".to_string(),
                column_type: ColumnType::Text,
                nullable: false,
            }],
            rows: vec![Row { values: vec![Value::Text("x".repeat(1_100_000))] }],
            affected_rows: 0,
        };

        write_result_set(&mut server, request_id, session_id, &result)
            .await
            .expect("write error frame");
        let (meta_header, meta_message) = read_frame(&mut client).await.expect("read meta");
        assert_eq!(meta_header.message_type, MessageType::ResultMeta);
        assert!(matches!(meta_message, db_protocol::ProtocolMessage::ResultMeta(_)));
        let (error_header, error_message) = read_frame(&mut client).await.expect("read error");
        assert_eq!(error_header.message_type, MessageType::Error);
        match error_message {
            db_protocol::ProtocolMessage::Error(error) => {
                assert!(error.message.contains("maximum frame size"));
            }
            other => panic!("expected error frame, got {other:?}"),
        }
    }
}
