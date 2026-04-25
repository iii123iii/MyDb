fn decode_page_image(payload: &[u8]) -> Result<DecodedPageImage> {
    if payload.len() < ENTRY_ID_SIZE + 2 + 8 + 1 {
        return Err(DbError::protocol("operation log page image record too short"));
    }

    let mut offset = 0;
    let mut entry_id = [0_u8; ENTRY_ID_SIZE];
    entry_id.copy_from_slice(&payload[..ENTRY_ID_SIZE]);
    offset += ENTRY_ID_SIZE;

    let path_len = u16::from_be_bytes([payload[offset], payload[offset + 1]]) as usize;
    offset += 2;
    if payload.len() < offset + path_len + 8 + 1 {
        return Err(DbError::protocol("operation log page image path truncated"));
    }
    let file_path = String::from_utf8(payload[offset..offset + path_len].to_vec())
        .map_err(|_| DbError::protocol("operation log page image path is invalid UTF-8"))?;
    offset += path_len;

    let page_id = u64::from_be_bytes([
        payload[offset],
        payload[offset + 1],
        payload[offset + 2],
        payload[offset + 3],
        payload[offset + 4],
        payload[offset + 5],
        payload[offset + 6],
        payload[offset + 7],
    ]);
    offset += 8;

    let has_bytes = payload[offset];
    offset += 1;
    let bytes = match has_bytes {
        0 => None,
        1 => {
            if payload.len() < offset + 4 {
                return Err(DbError::protocol("operation log page image length truncated"));
            }
            let image_len = u32::from_be_bytes([
                payload[offset],
                payload[offset + 1],
                payload[offset + 2],
                payload[offset + 3],
            ]) as usize;
            offset += 4;
            if payload.len() < offset + image_len {
                return Err(DbError::protocol("operation log page image bytes truncated"));
            }
            Some(payload[offset..offset + image_len].to_vec())
        }
        _ => return Err(DbError::protocol("operation log page image flag is invalid")),
    };

    Ok(DecodedPageImage { entry_id, file_path, page_id, bytes })
}

pub(crate) fn encode_distributed_txn_state(state: &DistributedTxnState) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&state.distributed_id);
    out.push(match state.role {
        DistributedTxnRole::Coordinator => 1,
        DistributedTxnRole::Participant => 2,
    });
    write_string(&mut out, &state.sql)?;
    match state.statement_entry_id {
        Some(entry_id) => {
            out.push(1);
            out.extend_from_slice(&entry_id);
        }
        None => out.push(0),
    }
    out.push(u8::from(state.local_applied));
    write_u64_list(&mut out, &state.remote_nodes)?;
    write_u64_list(&mut out, &state.remote_applied)?;
    out.push(u8::from(state.completed));
    Ok(out)
}
