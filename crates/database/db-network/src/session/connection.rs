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
    db_observability::connection_opened();
    let _connection_guard = ConnectionGuard;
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

    let mut prepared_statements = HashMap::<u64, PreparedStatement>::new();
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
                let started = std::time::Instant::now();
                let result = match coordinator.execute_sql_async(&sql).await {
                    Ok(result) => result,
                    Err(error) => {
                        db_observability::query_finished(
                            started.elapsed().as_millis() as u64,
                            false,
                        );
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
                db_observability::query_finished(started.elapsed().as_millis() as u64, true);
                write_result_set(&mut stream, header.request_id, session_id, &result).await?;
            }
            ProtocolMessage::ExecuteSqlBatch(ExecuteSqlBatch { sql }) => {
                let sql = sql.clone();
                let started = std::time::Instant::now();
                let results = match coordinator.execute_sql_batch_async(&sql).await {
                    Ok(results) => results,
                    Err(error) => {
                        db_observability::query_finished(
                            started.elapsed().as_millis() as u64,
                            false,
                        );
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
                db_observability::query_finished(started.elapsed().as_millis() as u64, true);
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
            ProtocolMessage::PrepareSql(PrepareSql { sql, .. }) => {
                let statement_id =
                    u64::from_be_bytes(next_identifier()[..8].try_into().expect("id length"));
                let statement = match db_sql_parser::parse_sql(&sql) {
                    Ok(statement) => statement,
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
                let parameter_count = statement.parameter_count();
                let validation_statement =
                    statement.bind_params(&vec![db_types::Value::Null; parameter_count])?;
                let prepare = coordinator.validate_prepared_statement(&validation_statement);
                match prepare {
                    Ok(()) => {
                        prepared_statements.insert(
                            statement_id,
                            PreparedStatement { original_sql: sql, statement, parameter_count },
                        );
                        write_message(
                            &mut stream,
                            header.request_id,
                            session_id,
                            ProtocolMessage::PrepareSqlResult(PrepareSqlResult {
                                statement_id,
                                parameters: Vec::new(),
                                result_columns: Vec::new(),
                            }),
                        )
                        .await?;
                    }
                    Err(error) => {
                        write_protocol_error(
                            &mut stream,
                            session_id,
                            header.request_id,
                            &error.message,
                        )
                        .await?;
                    }
                }
            }
            ProtocolMessage::ExecutePrepared(ExecutePrepared { statement_id, params }) => {
                let started = std::time::Instant::now();
                let Some(prepared) = prepared_statements.get(&statement_id).cloned() else {
                    db_observability::query_finished(started.elapsed().as_millis() as u64, false);
                    write_protocol_error(
                        &mut stream,
                        session_id,
                        header.request_id,
                        "unknown prepared statement",
                    )
                    .await?;
                    continue;
                };
                if params.len() != prepared.parameter_count {
                    db_observability::query_finished(started.elapsed().as_millis() as u64, false);
                    write_protocol_error(
                        &mut stream,
                        session_id,
                        header.request_id,
                        &format!(
                            "prepared statement expects {} parameters but received {}",
                            prepared.parameter_count,
                            params.len()
                        ),
                    )
                    .await?;
                    continue;
                }
                let statement = prepared.statement.bind_params(&params)?;
                let result = match coordinator
                    .execute_prepared_statement_async(statement, &prepared.original_sql)
                    .await
                {
                    Ok(result) => result,
                    Err(error) => {
                        db_observability::query_finished(
                            started.elapsed().as_millis() as u64,
                            false,
                        );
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
                db_observability::query_finished(started.elapsed().as_millis() as u64, true);
                write_result_set(&mut stream, header.request_id, session_id, &result).await?;
            }
            ProtocolMessage::ClosePrepared(ClosePrepared { statement_id }) => {
                prepared_statements.remove(&statement_id);
                write_result_set(
                    &mut stream,
                    header.request_id,
                    session_id,
                    &db_types::ResultSet::empty(0),
                )
                .await?;
            }
            ProtocolMessage::InternalExecuteSql(InternalExecuteSql { sql, distributed_txn_id }) => {
                let sql = sql.clone();
                let result = match match distributed_txn_id {
                    Some(txn_id) => {
                        coordinator.execute_local_sql_with_distributed_id_async(&sql, txn_id).await
                    }
                    None => coordinator.execute_local_sql_async(&sql).await,
                } {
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
                let prepare = coordinator.prepare_local_sql_async(&sql).await;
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
                let snapshot = coordinator.catalog_snapshot()?;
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
                let result = coordinator.apply_remote_replication(&table, leader_id, payload);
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
