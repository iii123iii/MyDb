pub fn decode_message(message_type: MessageType, body: &[u8]) -> Result<ProtocolMessage> {
    let mut cursor = Cursor::new(body);
    let message = match message_type {
        MessageType::ClientHello => ProtocolMessage::ClientHello(ClientHello {
            client_name: cursor.read_string()?,
            protocol_major: cursor.read_u16()?,
            protocol_minor: cursor.read_u16()?,
        }),
        MessageType::ServerHello => ProtocolMessage::ServerHello(ServerHello {
            server_name: cursor.read_string()?,
            protocol_major: cursor.read_u16()?,
            protocol_minor: cursor.read_u16()?,
            session_id: cursor.read_session_id()?,
        }),
        MessageType::AuthRequest => ProtocolMessage::AuthRequest(AuthRequest {
            username: cursor.read_string()?,
            password: cursor.read_string()?,
        }),
        MessageType::AuthResponse => ProtocolMessage::AuthResponse(AuthResponse {
            accepted: cursor.read_bool()?,
            message: cursor.read_string()?,
        }),
        MessageType::AuthResult => ProtocolMessage::AuthResult(AuthResult {
            ready: cursor.read_bool()?,
            message: cursor.read_string()?,
        }),
        MessageType::Ping => ProtocolMessage::Ping(Ping { payload: cursor.read_string()? }),
        MessageType::Pong => ProtocolMessage::Pong(Pong { payload: cursor.read_string()? }),
        MessageType::ExecuteSql => {
            ProtocolMessage::ExecuteSql(ExecuteSql { sql: cursor.read_string()? })
        }
        MessageType::ExecuteSqlBatch => {
            ProtocolMessage::ExecuteSqlBatch(ExecuteSqlBatch { sql: cursor.read_string()? })
        }
        MessageType::PrepareSql => {
            let name = if cursor.read_bool()? { Some(cursor.read_string()?) } else { None };
            ProtocolMessage::PrepareSql(PrepareSql { name, sql: cursor.read_string()? })
        }
        MessageType::PrepareSqlResult => {
            let statement_id = cursor.read_u64()?;
            let param_count = cursor.read_u32()? as usize;
            let mut parameters = Vec::with_capacity(param_count);
            for _ in 0..param_count {
                parameters.push(cursor.read_column_schema()?);
            }
            let column_count = cursor.read_u32()? as usize;
            let mut result_columns = Vec::with_capacity(column_count);
            for _ in 0..column_count {
                result_columns.push(cursor.read_column_schema()?);
            }
            ProtocolMessage::PrepareSqlResult(PrepareSqlResult {
                statement_id,
                parameters,
                result_columns,
            })
        }
        MessageType::ExecutePrepared => {
            let statement_id = cursor.read_u64()?;
            let params = cursor.read_row()?.values;
            ProtocolMessage::ExecutePrepared(ExecutePrepared { statement_id, params })
        }
        MessageType::ClosePrepared => {
            ProtocolMessage::ClosePrepared(ClosePrepared { statement_id: cursor.read_u64()? })
        }
        MessageType::InternalExecuteSql => {
            let sql = cursor.read_string()?;
            let distributed_txn_id = if cursor.read_bool()? {
                let mut id = [0_u8; 16];
                id.copy_from_slice(cursor.read_exact(16)?);
                Some(id)
            } else {
                None
            };
            ProtocolMessage::InternalExecuteSql(InternalExecuteSql { sql, distributed_txn_id })
        }
        MessageType::InternalPrepareSql => {
            ProtocolMessage::InternalPrepareSql(InternalPrepareSql { sql: cursor.read_string()? })
        }
        MessageType::InternalPrepareResult => {
            ProtocolMessage::InternalPrepareResult(InternalPrepareResult {
                accepted: cursor.read_bool()?,
                message: cursor.read_string()?,
            })
        }
        MessageType::InternalCatalogRequest => {
            ProtocolMessage::InternalCatalogRequest(InternalCatalogRequest)
        }
        MessageType::InternalCatalogSnapshot => {
            let len = cursor.read_u32()? as usize;
            let bytes = cursor.read_exact(len)?.to_vec();
            ProtocolMessage::InternalCatalogSnapshot(InternalCatalogSnapshot { bytes })
        }
        MessageType::InternalReplicateLog => {
            let table = cursor.read_string()?;
            let leader_id = cursor.read_u64()?;
            let len = cursor.read_u32()? as usize;
            let payload = cursor.read_exact(len)?.to_vec();
            ProtocolMessage::InternalReplicateLog(InternalReplicateLog {
                table,
                leader_id,
                payload,
            })
        }
        MessageType::InternalReplicateAck => {
            ProtocolMessage::InternalReplicateAck(InternalReplicateAck {
                accepted: cursor.read_bool()?,
                message: cursor.read_string()?,
            })
        }
        MessageType::ResultMeta => {
            let count = cursor.read_u32()? as usize;
            let mut columns = Vec::with_capacity(count);
            for _ in 0..count {
                columns.push(cursor.read_column_schema()?);
            }
            ProtocolMessage::ResultMeta(ResultMeta { columns })
        }
        MessageType::ResultChunk => {
            let count = cursor.read_u32()? as usize;
            let mut rows = Vec::with_capacity(count);
            for _ in 0..count {
                rows.push(cursor.read_row()?);
            }
            ProtocolMessage::ResultChunk(ResultChunk { rows })
        }
        MessageType::ResultComplete => {
            ProtocolMessage::ResultComplete(ResultComplete { affected_rows: cursor.read_u64()? })
        }
        MessageType::ResultBatchComplete => {
            ProtocolMessage::ResultBatchComplete(ResultBatchComplete {
                result_count: cursor.read_u32()?,
            })
        }
        MessageType::Error => ProtocolMessage::Error(ErrorResponse {
            code: cursor.read_u32()?,
            retryable: cursor.read_bool()?,
            message: cursor.read_string()?,
        }),
    };
    cursor.finish()?;
    Ok(message)
}
