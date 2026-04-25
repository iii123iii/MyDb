fn encode_distributed_txns(records: &[DistributedTxnRecord]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&(records.len() as u32).to_be_bytes());
    for record in records {
        out.extend_from_slice(&record.distributed_id);
        out.push(match record.role {
            DistributedTxnRole::Coordinator => 1,
            DistributedTxnRole::Participant => 2,
        });
        write_string(&mut out, &record.sql)?;
        match record.statement_entry_id {
            Some(entry_id) => {
                out.push(1);
                out.extend_from_slice(&entry_id);
            }
            None => out.push(0),
        }
        out.push(u8::from(record.local_applied));
        out.extend_from_slice(&(record.remote_nodes.len() as u32).to_be_bytes());
        for node_id in &record.remote_nodes {
            out.extend_from_slice(&node_id.to_be_bytes());
        }
        out.extend_from_slice(&(record.remote_applied.len() as u32).to_be_bytes());
        for node_id in &record.remote_applied {
            out.extend_from_slice(&node_id.to_be_bytes());
        }
        out.push(u8::from(record.completed));
    }
    Ok(out)
}

fn decode_distributed_txns(bytes: &[u8]) -> Result<Vec<DistributedTxnRecord>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut offset = 0;
    let count = read_u32(bytes, &mut offset)? as usize;
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        let distributed_id = read_id(bytes, &mut offset)?;
        let role = match read_u8(bytes, &mut offset)? {
            1 => DistributedTxnRole::Coordinator,
            2 => DistributedTxnRole::Participant,
            _ => return Err(DbError::protocol("distributed state role is invalid")),
        };
        let sql = read_string(bytes, &mut offset)?;
        let statement_entry_id = match read_u8(bytes, &mut offset)? {
            0 => None,
            1 => Some(read_id(bytes, &mut offset)?),
            _ => return Err(DbError::protocol("distributed state statement id flag is invalid")),
        };
        let local_applied = read_u8(bytes, &mut offset)? != 0;
        let remote_nodes = read_u64_list(bytes, &mut offset)?;
        let remote_applied = read_u64_list(bytes, &mut offset)?;
        let completed = read_u8(bytes, &mut offset)? != 0;
        records.push(DistributedTxnRecord {
            role,
            distributed_id,
            sql,
            statement_entry_id,
            local_applied,
            remote_nodes,
            remote_applied,
            completed,
        });
    }
    Ok(records)
}

fn decode_replication_records(bytes: &[u8]) -> Result<Vec<ReplicationLogRecord>> {
    let mut records = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        if bytes.len() - offset < 4 {
            break;
        }
        let len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        offset += 4;
        if bytes.len() - offset < len {
            break;
        }
        let record_bytes = &bytes[offset..offset + len];
        offset += len;

        let mut record_offset = 0;
        let table = read_string(record_bytes, &mut record_offset)?;
        let leader_id = read_u64(record_bytes, &mut record_offset)?;
        let payload_len = read_u32(record_bytes, &mut record_offset)? as usize;
        let payload = read_slice(record_bytes, &mut record_offset, payload_len)?.to_vec();
        records.push(ReplicationLogRecord { table, leader_id, payload });
    }
    Ok(records)
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    out.extend_from_slice(
        &u32::try_from(bytes.len())
            .map_err(|_| DbError::invalid_input("distributed state string too large"))?
            .to_be_bytes(),
    );
    out.extend_from_slice(bytes);
    Ok(())
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = (*offset)
        .checked_add(len)
        .ok_or_else(|| DbError::protocol("distributed state offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("distributed state ended unexpectedly"));
    }
    let slice = &bytes[*offset..end];
    *offset = end;
    Ok(slice)
}

fn read_u8(bytes: &[u8], offset: &mut usize) -> Result<u8> {
    Ok(read_slice(bytes, offset, 1)?[0])
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32> {
    let slice = read_slice(bytes, offset, 4)?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let slice = read_slice(bytes, offset, 8)?;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_id(bytes: &[u8], offset: &mut usize) -> Result<[u8; 16]> {
    let slice = read_slice(bytes, offset, 16)?;
    let mut id = [0_u8; 16];
    id.copy_from_slice(slice);
    Ok(id)
}

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol("distributed state contains invalid UTF-8"))
}

fn read_u64_list(bytes: &[u8], offset: &mut usize) -> Result<Vec<u64>> {
    let count = read_u32(bytes, offset)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(read_u64(bytes, offset)?);
    }
    Ok(values)
}
