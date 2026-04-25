use std::sync::Arc;

use db_common::{DbError, Result, next_identifier};
use db_protocol::{
    AuthRequest, ClientHello, ClosePrepared, ExecutePrepared, ExecuteSql, ExecuteSqlBatch,
    FrameHeader, InternalCatalogRequest, InternalCatalogSnapshot, InternalExecuteSql,
    InternalPrepareResult, InternalPrepareSql, InternalReplicateAck, InternalReplicateLog,
    MessageType, PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR, Ping, PrepareSql, ProtocolMessage,
};
use db_protocol_codec::{read_frame, write_frame};
use db_types::ResultSet;
use db_types::Value;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::tls::{client_tls_config, host_from_addr};

pub struct ClientCore {
    stream: Box<dyn ClientTransport>,
    session_id: [u8; 16],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientTlsConfig {
    pub ca_cert_path: String,
    pub server_name: Option<String>,
}

trait ClientTransport: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T> ClientTransport for T where T: AsyncRead + AsyncWrite + Unpin + Send {}

impl ClientCore {
    pub async fn connect(addr: impl AsRef<str>, username: &str, password: &str) -> Result<Self> {
        let stream = TcpStream::connect(addr.as_ref()).await?;
        Self::connect_over_transport(Box::new(stream), username, password).await
    }

    pub async fn connect_tls(
        addr: impl AsRef<str>,
        username: &str,
        password: &str,
        tls: &ClientTlsConfig,
    ) -> Result<Self> {
        let server_name = tls.server_name.clone().unwrap_or_else(|| host_from_addr(addr.as_ref()));
        let server_name = ServerName::try_from(server_name)
            .map_err(|error| DbError::invalid_input(format!("invalid TLS server name: {error}")))?;
        let connector = TlsConnector::from(Arc::new(client_tls_config(tls)?));
        let stream = TcpStream::connect(addr.as_ref()).await?;
        let stream = connector
            .connect(server_name, stream)
            .await
            .map_err(|error| DbError::io(format!("TLS handshake failed: {error}")))?;
        Self::connect_over_transport(Box::new(stream), username, password).await
    }

    async fn connect_over_transport(
        mut stream: Box<dyn ClientTransport>,
        username: &str,
        password: &str,
    ) -> Result<Self> {
        let session_id = [0_u8; 16];

        let hello_header = FrameHeader {
            message_type: MessageType::ClientHello,
            flags: 0,
            request_id: next_identifier(),
            session_id,
        };
        let hello_message = ProtocolMessage::ClientHello(ClientHello {
            client_name: "db-client-rust".to_string(),
            protocol_major: PROTOCOL_VERSION_MAJOR,
            protocol_minor: PROTOCOL_VERSION_MINOR,
        });
        write_frame(&mut stream, &hello_header, &hello_message).await?;

        let (server_header, server_message) = read_frame(&mut stream).await?;
        let session_id = match server_message {
            ProtocolMessage::ServerHello(message)
                if server_header.request_id == hello_header.request_id
                    && server_header.session_id == message.session_id =>
            {
                message.session_id
            }
            _ => return Err(DbError::protocol("expected server hello from remote node")),
        };

        let auth_header = FrameHeader {
            message_type: MessageType::AuthRequest,
            flags: 0,
            request_id: next_identifier(),
            session_id,
        };
        let auth_message = ProtocolMessage::AuthRequest(AuthRequest {
            username: username.to_string(),
            password: password.to_string(),
        });
        write_frame(&mut stream, &auth_header, &auth_message).await?;

        let (auth_response_header, auth_response) = read_frame(&mut stream).await?;
        match auth_response {
            ProtocolMessage::AuthResponse(message)
                if message.accepted
                    && auth_response_header.request_id == auth_header.request_id
                    && auth_response_header.session_id == session_id =>
            {
                let (result_header, result) = read_frame(&mut stream).await?;
                match result {
                    ProtocolMessage::AuthResult(ready)
                        if ready.ready
                            && result_header.request_id == auth_header.request_id
                            && result_header.session_id == session_id =>
                    {
                        Ok(Self { stream, session_id })
                    }
                    ProtocolMessage::Error(error) => Err(DbError::authentication(error.message)),
                    _ => Err(DbError::protocol("expected auth result from remote node")),
                }
            }
            ProtocolMessage::AuthResponse(message) => Err(DbError::authentication(message.message)),
            ProtocolMessage::Error(error) => Err(DbError::authentication(error.message)),
            _ => Err(DbError::protocol("expected auth response from remote node")),
        }
    }

    pub async fn ping(&mut self, payload: impl Into<String>) -> Result<String> {
        let header = self.header(MessageType::Ping);
        let message = ProtocolMessage::Ping(Ping { payload: payload.into() });
        write_frame(&mut self.stream, &header, &message).await?;

        let (response_header, response) = read_frame(&mut self.stream).await?;
        match response {
            ProtocolMessage::Pong(message)
                if response_header.request_id == header.request_id
                    && response_header.session_id == self.session_id =>
            {
                Ok(message.payload)
            }
            ProtocolMessage::Error(error) => Err(DbError::protocol(error.message)),
            _ => Err(DbError::protocol("expected pong response")),
        }
    }

    pub async fn execute_sql(&mut self, sql: impl Into<String>) -> Result<ResultSet> {
        let header = self.header(MessageType::ExecuteSql);
        let message = ProtocolMessage::ExecuteSql(ExecuteSql { sql: sql.into() });
        self.execute_request(header, message).await
    }

    pub async fn execute_sql_batch(&mut self, sql: impl Into<String>) -> Result<Vec<ResultSet>> {
        let header = self.header(MessageType::ExecuteSqlBatch);
        let message = ProtocolMessage::ExecuteSqlBatch(ExecuteSqlBatch { sql: sql.into() });
        write_frame(&mut self.stream, &header, &message).await?;

        let mut results = Vec::new();
        loop {
            let (response_header, response) = read_frame(&mut self.stream).await?;
            if response_header.request_id != header.request_id
                || response_header.session_id != self.session_id
            {
                return Err(DbError::protocol("unexpected batch response frame"));
            }
            match response {
                ProtocolMessage::ResultBatchComplete(complete) => {
                    if complete.result_count as usize != results.len() {
                        return Err(DbError::protocol("batch result count mismatch"));
                    }
                    return Ok(results);
                }
                ProtocolMessage::ResultMeta(meta) => {
                    results.push(self.read_result_set_after_meta(header.request_id, meta).await?);
                }
                ProtocolMessage::Error(error) => return Err(DbError::query(error.message)),
                _ => return Err(DbError::protocol("expected batch result metadata frame")),
            }
        }
    }

    pub async fn prepare_sql(&mut self, sql: impl Into<String>) -> Result<u64> {
        let header = self.header(MessageType::PrepareSql);
        let message = ProtocolMessage::PrepareSql(PrepareSql { name: None, sql: sql.into() });
        write_frame(&mut self.stream, &header, &message).await?;

        let (response_header, response) = read_frame(&mut self.stream).await?;
        match response {
            ProtocolMessage::PrepareSqlResult(result)
                if response_header.request_id == header.request_id
                    && response_header.session_id == self.session_id =>
            {
                Ok(result.statement_id)
            }
            ProtocolMessage::Error(error) => Err(DbError::query(error.message)),
            _ => Err(DbError::protocol("expected prepare result frame")),
        }
    }

    pub async fn execute_prepared(
        &mut self,
        statement_id: u64,
        params: Vec<Value>,
    ) -> Result<ResultSet> {
        let header = self.header(MessageType::ExecutePrepared);
        let message = ProtocolMessage::ExecutePrepared(ExecutePrepared { statement_id, params });
        self.execute_request(header, message).await
    }

    pub async fn close_prepared(&mut self, statement_id: u64) -> Result<()> {
        let header = self.header(MessageType::ClosePrepared);
        let message = ProtocolMessage::ClosePrepared(ClosePrepared { statement_id });
        self.execute_request(header, message).await.map(|_| ())
    }

    pub async fn execute_internal_sql(&mut self, sql: impl Into<String>) -> Result<ResultSet> {
        self.execute_internal_sql_with_id(sql, None).await
    }

    pub async fn execute_internal_sql_with_id(
        &mut self,
        sql: impl Into<String>,
        distributed_txn_id: Option<[u8; 16]>,
    ) -> Result<ResultSet> {
        let header = self.header(MessageType::InternalExecuteSql);
        let message = ProtocolMessage::InternalExecuteSql(InternalExecuteSql {
            sql: sql.into(),
            distributed_txn_id,
        });
        self.execute_request(header, message).await
    }

    pub async fn prepare_internal_sql(&mut self, sql: impl Into<String>) -> Result<()> {
        let header = self.header(MessageType::InternalPrepareSql);
        let message = ProtocolMessage::InternalPrepareSql(InternalPrepareSql { sql: sql.into() });
        write_frame(&mut self.stream, &header, &message).await?;

        let (response_header, response) = read_frame(&mut self.stream).await?;
        match response {
            ProtocolMessage::InternalPrepareResult(InternalPrepareResult {
                accepted: true,
                ..
            }) if response_header.request_id == header.request_id
                && response_header.session_id == self.session_id =>
            {
                Ok(())
            }
            ProtocolMessage::InternalPrepareResult(result) => Err(DbError::query(result.message)),
            ProtocolMessage::Error(error) => Err(DbError::query(error.message)),
            _ => Err(DbError::protocol("expected prepare result frame")),
        }
    }

    pub async fn fetch_catalog_snapshot(&mut self) -> Result<Vec<u8>> {
        let header = self.header(MessageType::InternalCatalogRequest);
        let message = ProtocolMessage::InternalCatalogRequest(InternalCatalogRequest);
        write_frame(&mut self.stream, &header, &message).await?;

        let (response_header, response) = read_frame(&mut self.stream).await?;
        match response {
            ProtocolMessage::InternalCatalogSnapshot(InternalCatalogSnapshot { bytes })
                if response_header.request_id == header.request_id
                    && response_header.session_id == self.session_id =>
            {
                Ok(bytes)
            }
            ProtocolMessage::Error(error) => Err(DbError::query(error.message)),
            _ => Err(DbError::protocol("expected catalog snapshot frame")),
        }
    }

    pub async fn replicate_log(
        &mut self,
        table: &str,
        leader_id: u64,
        payload: Vec<u8>,
    ) -> Result<()> {
        let header = self.header(MessageType::InternalReplicateLog);
        let message = ProtocolMessage::InternalReplicateLog(InternalReplicateLog {
            table: table.to_string(),
            leader_id,
            payload,
        });
        write_frame(&mut self.stream, &header, &message).await?;

        let (response_header, response) = read_frame(&mut self.stream).await?;
        match response {
            ProtocolMessage::InternalReplicateAck(InternalReplicateAck {
                accepted: true, ..
            }) if response_header.request_id == header.request_id
                && response_header.session_id == self.session_id =>
            {
                Ok(())
            }
            ProtocolMessage::InternalReplicateAck(result) => Err(DbError::query(result.message)),
            ProtocolMessage::Error(error) => Err(DbError::query(error.message)),
            _ => Err(DbError::protocol("expected replicate ack frame")),
        }
    }

    async fn execute_request(
        &mut self,
        header: FrameHeader,
        message: ProtocolMessage,
    ) -> Result<ResultSet> {
        write_frame(&mut self.stream, &header, &message).await?;

        let (meta_header, meta_message) = read_frame(&mut self.stream).await?;
        let meta = match meta_message {
            ProtocolMessage::ResultMeta(meta)
                if meta_header.request_id == header.request_id
                    && meta_header.session_id == self.session_id =>
            {
                meta
            }
            ProtocolMessage::Error(error) => return Err(DbError::query(error.message)),
            _ => return Err(DbError::protocol("expected result metadata frame")),
        };

        self.read_result_set_after_meta(header.request_id, meta).await
    }

    async fn read_result_set_after_meta(
        &mut self,
        request_id: [u8; 16],
        meta: db_protocol::ResultMeta,
    ) -> Result<ResultSet> {
        let mut rows = Vec::new();
        loop {
            let (response_header, response) = read_frame(&mut self.stream).await?;
            if response_header.request_id != request_id
                || response_header.session_id != self.session_id
            {
                return Err(DbError::protocol("unexpected result frame"));
            }
            match response {
                ProtocolMessage::ResultChunk(chunk) => rows.extend(chunk.rows),
                ProtocolMessage::ResultComplete(complete) => {
                    return Ok(ProtocolMessage::into_result_set(meta, rows, complete));
                }
                ProtocolMessage::Error(error) => return Err(DbError::query(error.message)),
                _ => return Err(DbError::protocol("expected result chunk or completion frame")),
            }
        }
    }

    fn header(&self, message_type: MessageType) -> FrameHeader {
        FrameHeader {
            message_type,
            flags: 0,
            request_id: next_identifier(),
            session_id: self.session_id,
        }
    }
}
