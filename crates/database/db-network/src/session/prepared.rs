struct ConnectionGuard;

#[derive(Clone)]
struct PreparedStatement {
    original_sql: String,
    statement: Statement,
    parameter_count: usize,
}

const RESULT_CHUNK_TARGET_BYTES: usize = 768 * 1024;

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        db_observability::connection_closed();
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
    let mut chunk = Vec::new();
    for row in &result.rows {
        let single = ProtocolMessage::ResultChunk(ResultChunk { rows: vec![row.clone()] });
        let single_size = encode_message(&single)?.len();
        if single_size > MAX_BODY_SIZE {
            return write_protocol_error(
                stream,
                session_id,
                request_id,
                "single result row exceeds configured maximum frame size",
            )
            .await;
        }

        let mut candidate = chunk.clone();
        candidate.push(row.clone());
        let candidate_message = ProtocolMessage::ResultChunk(ResultChunk { rows: candidate });
        if !chunk.is_empty() && encode_message(&candidate_message)?.len() > RESULT_CHUNK_TARGET_BYTES
        {
            write_message(
                stream,
                request_id,
                session_id,
                ProtocolMessage::ResultChunk(ResultChunk { rows: chunk }),
            )
            .await?;
            chunk = vec![row.clone()];
        } else {
            chunk = match candidate_message {
                ProtocolMessage::ResultChunk(chunk) => chunk.rows,
                _ => unreachable!("candidate is always a result chunk"),
            };
        }
    }
    if !chunk.is_empty() {
        write_message(
            stream,
            request_id,
            session_id,
            ProtocolMessage::ResultChunk(ResultChunk { rows: chunk }),
        )
        .await?;
    }
    write_message(
        stream,
        request_id,
        session_id,
        ProtocolMessage::ResultComplete(ResultComplete { affected_rows: result.affected_rows }),
    )
    .await
}
