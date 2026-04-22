use std::sync::Arc;

use db_auth::Authenticator;
use db_common::{DbError, Result, next_identifier};
use db_coordinator::DatabaseCoordinator;
use db_protocol::{
    AuthResponse, AuthResult, ClientHello, ExecuteSql, ExecuteSqlBatch, InternalCatalogRequest,
    InternalCatalogSnapshot, InternalExecuteSql, InternalPrepareResult, InternalPrepareSql,
    InternalReplicateAck, InternalReplicateLog, PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR,
    Ping, Pong, ProtocolMessage, ResultBatchComplete, ResultChunk, ResultComplete, ResultMeta,
    ServerHello,
};
use db_protocol_codec::read_frame;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

use crate::server::ServerConfig;
use crate::wire::{write_message, write_protocol_error};

pub(crate) async fn handle_client(
    stream: TcpStream,
    tls_acceptor: Option<TlsAcceptor>,
    config: Arc<ServerConfig>,
    auth: Arc<Authenticator>,
    coordinator: Arc<DatabaseCoordinator>,
) -> Result<()> {
    match tls_acceptor {
        Some(acceptor) => {
            let stream = acceptor
                .accept(stream)
                .await
                .map_err(|error| DbError::io(format!("TLS handshake failed: {error}")))?;
            handle_connection(stream, config, auth, coordinator).await
        }
        None => handle_connection(stream, config, auth, coordinator).await,
    }
}

async fn handle_connection<S>(
    mut stream: S,
    config: Arc<ServerConfig>,
    auth: Arc<Authenticator>,
    coordinator: Arc<DatabaseCoordinator>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (hello_header, hello_message) = read_frame(&mut stream).await?;
    let client_hello = match hello_message {
        ProtocolMessage::ClientHello(message) => message,
        _ => {
            return write_protocol_error(
                &mut stream,
                [0_u8; 16],
                hello_header.request_id,
                "expected client hello as first frame",
            )
            .await;
        }
    };

    validate_client_hello(&client_hello)?;
    let session_id = next_identifier();
    write_message(
        &mut stream,
        hello_header.request_id,
        session_id,
        ProtocolMessage::ServerHello(ServerHello {
            server_name: config.server_name.clone(),
            protocol_major: PROTOCOL_VERSION_MAJOR,
            protocol_minor: PROTOCOL_VERSION_MINOR,
            session_id,
        }),
    )
    .await?;

    let (auth_header, auth_message) = read_frame(&mut stream).await?;
    if auth_header.session_id != session_id {
        return write_protocol_error(
            &mut stream,
            session_id,
            auth_header.request_id,
            "auth request used an invalid session id",
        )
        .await;
    }
    let auth_request = match auth_message {
        ProtocolMessage::AuthRequest(message) => message,
        _ => {
            return write_protocol_error(
                &mut stream,
                session_id,
                auth_header.request_id,
                "expected auth request after hello",
            )
            .await;
        }
    };

    if let Err(error) = auth.authenticate(&auth_request.username, &auth_request.password) {
        write_message(
            &mut stream,
            auth_header.request_id,
            session_id,
            ProtocolMessage::AuthResponse(AuthResponse { accepted: false, message: error.message }),
        )
        .await?;
        return write_protocol_error(
            &mut stream,
            session_id,
            auth_header.request_id,
            "authentication failed",
        )
        .await;
    }

    write_message(
        &mut stream,
        auth_header.request_id,
        session_id,
        ProtocolMessage::AuthResponse(AuthResponse {
            accepted: true,
            message: "authentication accepted".to_string(),
        }),
    )
    .await?;
    write_message(
        &mut stream,
        auth_header.request_id,
        session_id,
        ProtocolMessage::AuthResult(AuthResult {
            ready: true,
            message: "session ready".to_string(),
        }),
    )
    .await?;

    loop {
        let (header, message) = read_frame(&mut stream).await?;
        if header.session_id != session_id {
            write_protocol_error(
                &mut stream,
                session_id,
                header.request_id,
                "message used an invalid session id",
            )
            .await?;
            continue;
        }
        match message {
            ProtocolMessage::Ping(Ping { payload }) => {
                write_message(
                    &mut stream,
                    header.request_id,
                    session_id,
                    ProtocolMessage::Pong(Pong { payload }),
                )
                .await?;
            }
            ProtocolMessage::ExecuteSql(ExecuteSql { sql }) => {
                let sql = sql.clone();
                let coordinator = Arc::clone(&coordinator);
                let result =
                    match tokio::task::spawn_blocking(move || coordinator.execute_sql(&sql))
                        .await
                        .map_err(|error| {
                        DbError::invalid_state(format!("query task join error: {error}"))
                    })? {
                        Ok(result) => result,
                        Err(error) => {
                            write_protocol_error(
                                &mut stream,
                                session_id,
                                header.request_id,
                                &error.message,
                            )
                            .await?;
                            continue;
                        }
                    };
                write_result_set(&mut stream, header.request_id, session_id, &result).await?;
            }
            ProtocolMessage::ExecuteSqlBatch(ExecuteSqlBatch { sql }) => {
                let sql = sql.clone();
                let coordinator = Arc::clone(&coordinator);
                let results =
                    match tokio::task::spawn_blocking(move || coordinator.execute_sql_batch(&sql))
                        .await
                        .map_err(|error| {
                            DbError::invalid_state(format!("batch query task join error: {error}"))
                        })? {
                        Ok(results) => results,
                        Err(error) => {
                            write_protocol_error(
                                &mut stream,
                                session_id,
                                header.request_id,
                                &error.message,
                            )
                            .await?;
                            continue;
                        }
                    };
                for result in &results {
                    write_result_set(&mut stream, header.request_id, session_id, result).await?;
                }
                write_message(
                    &mut stream,
                    header.request_id,
                    session_id,
                    ProtocolMessage::ResultBatchComplete(ResultBatchComplete {
                        result_count: results.len() as u32,
                    }),
                )
                .await?;
            }
            ProtocolMessage::InternalExecuteSql(InternalExecuteSql { sql, distributed_txn_id }) => {
                let sql = sql.clone();
                let coordinator = Arc::clone(&coordinator);
                let result = match tokio::task::spawn_blocking(move || match distributed_txn_id {
                    Some(txn_id) => coordinator.execute_local_sql_with_distributed_id(&sql, txn_id),
                    None => coordinator.execute_local_sql(&sql),
                })
                .await
                .map_err(|error| {
                    DbError::invalid_state(format!("internal query task join error: {error}"))
                })? {
                    Ok(result) => result,
                    Err(error) => {
                        write_protocol_error(
                            &mut stream,
                            session_id,
                            header.request_id,
                            &error.message,
                        )
                        .await?;
                        continue;
                    }
                };
                write_result_set(&mut stream, header.request_id, session_id, &result).await?;
            }
            ProtocolMessage::InternalPrepareSql(InternalPrepareSql { sql }) => {
                let sql = sql.clone();
                let coordinator = Arc::clone(&coordinator);
                let prepare =
                    tokio::task::spawn_blocking(move || coordinator.prepare_local_sql(&sql))
                        .await
                        .map_err(|error| {
                            DbError::invalid_state(format!("prepare task join error: {error}"))
                        })?;
                match prepare {
                    Ok(()) => {
                        write_message(
                            &mut stream,
                            header.request_id,
                            session_id,
                            ProtocolMessage::InternalPrepareResult(InternalPrepareResult {
                                accepted: true,
                                message: "prepared".to_string(),
                            }),
                        )
                        .await?;
                    }
                    Err(error) => {
                        write_message(
                            &mut stream,
                            header.request_id,
                            session_id,
                            ProtocolMessage::InternalPrepareResult(InternalPrepareResult {
                                accepted: false,
                                message: error.message,
                            }),
                        )
                        .await?;
                    }
                }
            }
            ProtocolMessage::InternalCatalogRequest(InternalCatalogRequest) => {
                let coordinator = Arc::clone(&coordinator);
                let snapshot = tokio::task::spawn_blocking(move || coordinator.catalog_snapshot())
                    .await
                    .map_err(|error| {
                        DbError::invalid_state(format!("catalog task join error: {error}"))
                    })??;
                write_message(
                    &mut stream,
                    header.request_id,
                    session_id,
                    ProtocolMessage::InternalCatalogSnapshot(InternalCatalogSnapshot {
                        bytes: snapshot,
                    }),
                )
                .await?;
            }
            ProtocolMessage::InternalReplicateLog(InternalReplicateLog {
                table,
                leader_id,
                payload,
            }) => {
                let coordinator = Arc::clone(&coordinator);
                let result = tokio::task::spawn_blocking(move || {
                    coordinator.apply_remote_replication(&table, leader_id, payload)
                })
                .await
                .map_err(|error| {
                    DbError::invalid_state(format!("replication task join error: {error}"))
                })?;
                match result {
                    Ok(()) => {
                        write_message(
                            &mut stream,
                            header.request_id,
                            session_id,
                            ProtocolMessage::InternalReplicateAck(InternalReplicateAck {
                                accepted: true,
                                message: "replicated".to_string(),
                            }),
                        )
                        .await?;
                    }
                    Err(error) => {
                        write_message(
                            &mut stream,
                            header.request_id,
                            session_id,
                            ProtocolMessage::InternalReplicateAck(InternalReplicateAck {
                                accepted: false,
                                message: error.message,
                            }),
                        )
                        .await?;
                    }
                }
            }
            _ => {
                write_protocol_error(
                    &mut stream,
                    session_id,
                    header.request_id,
                    "unsupported message in ready state",
                )
                .await?;
            }
        }
    }
}

async fn write_result_set<S>(
    stream: &mut S,
    request_id: [u8; 16],
    session_id: [u8; 16],
    result: &db_types::ResultSet,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    write_message(
        stream,
        request_id,
        session_id,
        ProtocolMessage::ResultMeta(ResultMeta { columns: result.columns.clone() }),
    )
    .await?;
    write_message(
        stream,
        request_id,
        session_id,
        ProtocolMessage::ResultChunk(ResultChunk { rows: result.rows.clone() }),
    )
    .await?;
    write_message(
        stream,
        request_id,
        session_id,
        ProtocolMessage::ResultComplete(ResultComplete { affected_rows: result.affected_rows }),
    )
    .await
}

fn validate_client_hello(hello: &ClientHello) -> Result<()> {
    if hello.protocol_major != PROTOCOL_VERSION_MAJOR
        || hello.protocol_minor != PROTOCOL_VERSION_MINOR
    {
        return Err(DbError::protocol(format!(
            "client requested unsupported protocol version {}.{}",
            hello.protocol_major, hello.protocol_minor
        )));
    }
    Ok(())
}
