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
