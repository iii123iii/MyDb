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
