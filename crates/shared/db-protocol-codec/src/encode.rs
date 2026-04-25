pub fn encode_message(message: &ProtocolMessage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match message {
        ProtocolMessage::ClientHello(value) => {
            write_string(&mut out, &value.client_name)?;
            write_u16(&mut out, value.protocol_major);
            write_u16(&mut out, value.protocol_minor);
        }
        ProtocolMessage::ServerHello(value) => {
            write_string(&mut out, &value.server_name)?;
            write_u16(&mut out, value.protocol_major);
            write_u16(&mut out, value.protocol_minor);
            out.extend_from_slice(&value.session_id);
        }
        ProtocolMessage::AuthRequest(value) => {
            write_string(&mut out, &value.username)?;
            write_string(&mut out, &value.password)?;
        }
        ProtocolMessage::AuthResponse(value) => {
            write_bool(&mut out, value.accepted);
            write_string(&mut out, &value.message)?;
        }
        ProtocolMessage::AuthResult(value) => {
            write_bool(&mut out, value.ready);
            write_string(&mut out, &value.message)?;
        }
        ProtocolMessage::Ping(value) => write_string(&mut out, &value.payload)?,
        ProtocolMessage::Pong(value) => write_string(&mut out, &value.payload)?,
        ProtocolMessage::ExecuteSql(value) => write_string(&mut out, &value.sql)?,
        ProtocolMessage::ExecuteSqlBatch(value) => write_string(&mut out, &value.sql)?,
        ProtocolMessage::PrepareSql(value) => {
            match &value.name {
                Some(name) => {
                    write_bool(&mut out, true);
                    write_string(&mut out, name)?;
                }
                None => write_bool(&mut out, false),
            }
            write_string(&mut out, &value.sql)?;
        }
        ProtocolMessage::PrepareSqlResult(value) => {
            write_u64(&mut out, value.statement_id);
            write_u32(&mut out, value.parameters.len() as u32);
            for column in &value.parameters {
                write_column_schema(&mut out, column)?;
            }
            write_u32(&mut out, value.result_columns.len() as u32);
            for column in &value.result_columns {
                write_column_schema(&mut out, column)?;
            }
        }
        ProtocolMessage::ExecutePrepared(value) => {
            write_u64(&mut out, value.statement_id);
            write_row(&mut out, &Row { values: value.params.clone() })?;
        }
        ProtocolMessage::ClosePrepared(value) => write_u64(&mut out, value.statement_id),
        ProtocolMessage::InternalExecuteSql(value) => {
            write_string(&mut out, &value.sql)?;
            match value.distributed_txn_id {
                Some(id) => {
                    write_bool(&mut out, true);
                    out.extend_from_slice(&id);
                }
                None => write_bool(&mut out, false),
            }
        }
        ProtocolMessage::InternalPrepareSql(value) => write_string(&mut out, &value.sql)?,
        ProtocolMessage::InternalPrepareResult(value) => {
            write_bool(&mut out, value.accepted);
            write_string(&mut out, &value.message)?;
        }
        ProtocolMessage::InternalCatalogRequest(_) => {}
        ProtocolMessage::InternalCatalogSnapshot(value) => {
            write_u32(&mut out, value.bytes.len() as u32);
            out.extend_from_slice(&value.bytes);
        }
        ProtocolMessage::InternalReplicateLog(value) => {
            write_string(&mut out, &value.table)?;
            write_u64(&mut out, value.leader_id);
            write_u32(&mut out, value.payload.len() as u32);
            out.extend_from_slice(&value.payload);
        }
        ProtocolMessage::InternalReplicateAck(value) => {
            write_bool(&mut out, value.accepted);
            write_string(&mut out, &value.message)?;
        }
        ProtocolMessage::ResultMeta(value) => {
            write_u32(&mut out, value.columns.len() as u32);
            for column in &value.columns {
                write_column_schema(&mut out, column)?;
            }
        }
        ProtocolMessage::ResultChunk(value) => {
            write_u32(&mut out, value.rows.len() as u32);
            for row in &value.rows {
                write_row(&mut out, row)?;
            }
        }
        ProtocolMessage::ResultComplete(value) => write_u64(&mut out, value.affected_rows),
        ProtocolMessage::ResultBatchComplete(value) => write_u32(&mut out, value.result_count),
        ProtocolMessage::Error(value) => {
            write_u32(&mut out, value.code);
            write_bool(&mut out, value.retryable);
            write_string(&mut out, &value.message)?;
        }
    }
    Ok(out)
}
