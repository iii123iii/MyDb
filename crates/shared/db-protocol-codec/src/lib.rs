use db_common::{DbError, Result, SessionId, simple_checksum};
use db_protocol::{
    AuthRequest, AuthResponse, AuthResult, ClientHello, ErrorResponse, ExecuteSql, ExecuteSqlBatch,
    FrameHeader, InternalCatalogRequest, InternalCatalogSnapshot, InternalExecuteSql,
    InternalPrepareResult, InternalPrepareSql, InternalReplicateAck, InternalReplicateLog,
    MessageType, PROTOCOL_MAGIC, PROTOCOL_VERSION_MAJOR, PROTOCOL_VERSION_MINOR, Ping, Pong,
    ProtocolMessage, ResultBatchComplete, ResultChunk, ResultComplete, ResultMeta, ServerHello,
};
use db_types::{ColumnSchema, ColumnType, Row, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const HEADER_LENGTH: u32 = 60;
const MAX_BODY_SIZE: usize = 1024 * 1024;

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    header: &FrameHeader,
    message: &ProtocolMessage,
) -> Result<()> {
    let body = encode_message(message)?;
    let mut frame = Vec::with_capacity(HEADER_LENGTH as usize + body.len());

    frame.extend_from_slice(&PROTOCOL_MAGIC);
    frame.extend_from_slice(&PROTOCOL_VERSION_MAJOR.to_be_bytes());
    frame.extend_from_slice(&PROTOCOL_VERSION_MINOR.to_be_bytes());
    frame.extend_from_slice(&(header.message_type as u16).to_be_bytes());
    frame.extend_from_slice(&header.flags.to_be_bytes());
    frame.extend_from_slice(&HEADER_LENGTH.to_be_bytes());
    frame.extend_from_slice(&(body.len() as u64).to_be_bytes());
    frame.extend_from_slice(&header.request_id);
    frame.extend_from_slice(&header.session_id);
    frame.extend_from_slice(&simple_checksum(&body).to_be_bytes());
    frame.extend_from_slice(&body);

    writer.write_all(&frame).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<(FrameHeader, ProtocolMessage)> {
    let mut fixed = [0_u8; HEADER_LENGTH as usize];
    reader.read_exact(&mut fixed).await?;

    if fixed[..4] != PROTOCOL_MAGIC {
        return Err(DbError::protocol("invalid protocol magic"));
    }

    let version_major = u16::from_be_bytes([fixed[4], fixed[5]]);
    let version_minor = u16::from_be_bytes([fixed[6], fixed[7]]);
    if version_major != PROTOCOL_VERSION_MAJOR || version_minor != PROTOCOL_VERSION_MINOR {
        return Err(DbError::protocol(format!(
            "unsupported protocol version {version_major}.{version_minor}"
        )));
    }

    let message_type_raw = u16::from_be_bytes([fixed[8], fixed[9]]);
    let message_type = MessageType::from_raw(message_type_raw)
        .ok_or_else(|| DbError::protocol(format!("unknown message type: {message_type_raw}")))?;
    let flags = u16::from_be_bytes([fixed[10], fixed[11]]);
    let header_length = u32::from_be_bytes([fixed[12], fixed[13], fixed[14], fixed[15]]);
    if header_length != HEADER_LENGTH {
        return Err(DbError::protocol(format!("unexpected header length: {header_length}")));
    }

    let body_length = u64::from_be_bytes([
        fixed[16], fixed[17], fixed[18], fixed[19], fixed[20], fixed[21], fixed[22], fixed[23],
    ]) as usize;
    if body_length > MAX_BODY_SIZE {
        return Err(DbError::protocol("frame body exceeds configured maximum size"));
    }
    let mut request_id = [0_u8; 16];
    request_id.copy_from_slice(&fixed[24..40]);
    let mut session_id = [0_u8; 16];
    session_id.copy_from_slice(&fixed[40..56]);
    let checksum = u32::from_be_bytes([fixed[56], fixed[57], fixed[58], fixed[59]]);

    let mut body = vec![0_u8; body_length];
    reader.read_exact(&mut body).await?;
    if simple_checksum(&body) != checksum {
        return Err(DbError::protocol("frame checksum mismatch"));
    }

    let header = FrameHeader { message_type, flags, request_id, session_id };
    let message = decode_message(message_type, &body)?;
    Ok((header, message))
}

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

fn write_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn write_bool(out: &mut Vec<u8>, value: bool) {
    out.push(u8::from(value));
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| DbError::invalid_input("string too large for protocol payload"))?;
    write_u32(out, len);
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_column_schema(out: &mut Vec<u8>, column: &ColumnSchema) -> Result<()> {
    write_string(out, &column.name)?;
    out.push(column.column_type.into());
    write_bool(out, column.nullable);
    Ok(())
}

fn write_row(out: &mut Vec<u8>, row: &Row) -> Result<()> {
    write_u32(out, row.values.len() as u32);
    for value in &row.values {
        match value {
            Value::Null => out.push(0),
            Value::SmallInt(inner) => {
                out.push(5);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::Integer(inner) => {
                out.push(1);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::BigInt(inner) => {
                out.push(2);
                out.extend_from_slice(&inner.to_be_bytes());
            }
            Value::Boolean(inner) => {
                out.push(3);
                write_bool(out, *inner);
            }
            Value::Text(inner) => {
                out.push(4);
                write_string(out, inner)?;
            }
            Value::Real(inner) => {
                out.push(6);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Double(inner) => {
                out.push(7);
                out.extend_from_slice(&inner.to_bits().to_be_bytes());
            }
            Value::Numeric(inner) => {
                out.push(8);
                write_string(out, inner)?;
            }
            Value::Date(inner) => {
                out.push(9);
                write_string(out, inner)?;
            }
            Value::Timestamp(inner) => {
                out.push(10);
                write_string(out, inner)?;
            }
            Value::Binary(inner) => {
                out.push(11);
                write_u32(out, inner.len() as u32);
                out.extend_from_slice(inner);
            }
            Value::Json(inner) => {
                out.push(12);
                write_string(out, inner)?;
            }
            Value::Uuid(inner) => {
                out.push(13);
                write_string(out, inner)?;
            }
        }
    }
    Ok(())
}

struct Cursor<'a> {
    body: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(body: &'a [u8]) -> Self {
        Self { body, offset: 0 }
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| DbError::protocol("protocol body offset overflow"))?;
        if end > self.body.len() {
            return Err(DbError::protocol("protocol body ended unexpectedly"));
        }
        let slice = &self.body[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> Result<u16> {
        let bytes = self.read_exact(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32> {
        let bytes = self.read_exact(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64> {
        let bytes = self.read_exact(8)?;
        Ok(u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_bool(&mut self) -> Result<bool> {
        Ok(match self.read_exact(1)?[0] {
            0 => false,
            1 => true,
            _ => return Err(DbError::protocol("invalid boolean tag")),
        })
    }

    fn read_string(&mut self) -> Result<String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_exact(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| DbError::protocol("invalid UTF-8 string"))
    }

    fn read_session_id(&mut self) -> Result<SessionId> {
        let bytes = self.read_exact(16)?;
        let mut id = [0_u8; 16];
        id.copy_from_slice(bytes);
        Ok(id)
    }

    fn read_column_schema(&mut self) -> Result<ColumnSchema> {
        let name = self.read_string()?;
        let type_tag = self.read_exact(1)?[0];
        let column_type = ColumnType::try_from(type_tag)?;
        let nullable = self.read_bool()?;
        Ok(ColumnSchema { name, column_type, nullable })
    }

    fn read_row(&mut self) -> Result<Row> {
        let count = self.read_u32()? as usize;
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            let tag = self.read_exact(1)?[0];
            let value = match tag {
                0 => Value::Null,
                1 => {
                    let bytes = self.read_exact(4)?;
                    Value::Integer(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                }
                2 => {
                    let bytes = self.read_exact(8)?;
                    Value::BigInt(i64::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ]))
                }
                3 => Value::Boolean(self.read_bool()?),
                4 => Value::Text(self.read_string()?),
                5 => {
                    let bytes = self.read_exact(2)?;
                    Value::SmallInt(i16::from_be_bytes([bytes[0], bytes[1]]))
                }
                6 => {
                    let bytes = self.read_exact(4)?;
                    Value::Real(f32::from_bits(u32::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3],
                    ])))
                }
                7 => {
                    let bytes = self.read_exact(8)?;
                    Value::Double(f64::from_bits(u64::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ])))
                }
                8 => Value::Numeric(self.read_string()?),
                9 => Value::Date(self.read_string()?),
                10 => Value::Timestamp(self.read_string()?),
                11 => {
                    let len = self.read_u32()? as usize;
                    Value::Binary(self.read_exact(len)?.to_vec())
                }
                12 => Value::Json(self.read_string()?),
                13 => Value::Uuid(self.read_string()?),
                _ => return Err(DbError::protocol("unknown value tag")),
            };
            values.push(value);
        }
        Ok(Row { values })
    }

    fn finish(&self) -> Result<()> {
        if self.offset == self.body.len() {
            Ok(())
        } else {
            Err(DbError::protocol("protocol body has trailing bytes"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_common::next_identifier;
    use db_protocol::ProtocolMessage;

    #[test]
    fn roundtrip_result_chunk() {
        let message = ProtocolMessage::ResultChunk(ResultChunk {
            rows: vec![Row { values: vec![Value::Integer(7), Value::Text("hello".to_string())] }],
        });

        let encoded = encode_message(&message).expect("encode");
        let decoded = decode_message(MessageType::ResultChunk, &encoded).expect("decode");
        assert_eq!(message, decoded);
    }

    #[test]
    fn roundtrip_batch_messages() {
        let request = ProtocolMessage::ExecuteSqlBatch(ExecuteSqlBatch {
            sql: "SELECT 1; SELECT 2;".to_string(),
        });
        let encoded = encode_message(&request).expect("encode request");
        let decoded =
            decode_message(MessageType::ExecuteSqlBatch, &encoded).expect("decode request");
        assert_eq!(request, decoded);

        let complete =
            ProtocolMessage::ResultBatchComplete(ResultBatchComplete { result_count: 2 });
        let encoded = encode_message(&complete).expect("encode complete");
        let decoded =
            decode_message(MessageType::ResultBatchComplete, &encoded).expect("decode complete");
        assert_eq!(complete, decoded);
    }

    #[tokio::test]
    async fn roundtrip_frame() {
        let header = FrameHeader {
            message_type: MessageType::Ping,
            flags: 0,
            request_id: next_identifier(),
            session_id: next_identifier(),
        };
        let message = ProtocolMessage::Ping(Ping { payload: "hello".to_string() });

        let (mut writer, mut reader) = tokio::io::duplex(1024);
        write_frame(&mut writer, &header, &message).await.expect("write");
        let (decoded_header, decoded_message) = read_frame(&mut reader).await.expect("read");

        assert_eq!(header, decoded_header);
        assert_eq!(message, decoded_message);
    }
}
