
pub(crate) fn decode_log(bytes: &[u8]) -> Result<DecodedLog> {
    let mut prepared = HashMap::new();
    let mut prepared_order = Vec::new();
    let mut committed = HashSet::new();
    let mut page_order = Vec::new();
    let mut pages = HashMap::new();
    let mut before_seen = HashSet::new();
    let mut after_seen = HashSet::new();
    let mut distributed_order = Vec::new();
    let mut distributed_states = HashMap::new();
    let mut offset = 0;

    while offset < bytes.len() {
        if bytes.len() - offset < 5 {
            break;
        }

        let record_kind = bytes[offset];
        offset += 1;
        let length = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        offset += 4;

        if bytes.len() - offset < length {
            break;
        }

        let payload = &bytes[offset..offset + length];
        match record_kind {
            RECORD_PREPARE => {
                if payload.len() < ENTRY_ID_SIZE {
                    return Err(DbError::protocol("operation log prepare record too short"));
                }
                let mut entry_id = [0_u8; ENTRY_ID_SIZE];
                entry_id.copy_from_slice(&payload[..ENTRY_ID_SIZE]);
                let entry = String::from_utf8(payload[ENTRY_ID_SIZE..].to_vec())
                    .map_err(|_| DbError::protocol("operation log contains invalid UTF-8"))?;
                prepared_order.push(entry_id);
                prepared.insert(entry_id, entry);
            }
            RECORD_COMMIT => {
                if payload.len() != ENTRY_ID_SIZE {
                    return Err(DbError::protocol(
                        "operation log commit record has invalid length",
                    ));
                }
                let mut entry_id = [0_u8; ENTRY_ID_SIZE];
                entry_id.copy_from_slice(payload);
                committed.insert(entry_id);
            }
            RECORD_PAGE_BEFORE | RECORD_PAGE_AFTER => {
                let page_image = decode_page_image(payload)?;
                let key = (page_image.entry_id, page_image.file_path.clone(), page_image.page_id);
                if !pages.contains_key(&key) {
                    page_order.push(key.clone());
                    pages.insert(
                        key.clone(),
                        PageDelta {
                            entry_id: page_image.entry_id,
                            file_path: page_image.file_path.clone(),
                            page_id: page_image.page_id,
                            before: None,
                            after: None,
                        },
                    );
                }
                let page = pages.get_mut(&key).expect("page delta inserted");
                if record_kind == RECORD_PAGE_BEFORE {
                    page.before = page_image.bytes;
                    before_seen.insert(key);
                } else {
                    page.after = page_image.bytes;
                    after_seen.insert(key);
                }
            }
            RECORD_DISTRIBUTED_TXN_STATE => {
                let state = decode_distributed_txn_state(payload)?;
                if !distributed_states.contains_key(&state.distributed_id) {
                    distributed_order.push(state.distributed_id);
                }
                distributed_states.insert(state.distributed_id, state);
            }
            _ => {
                return Err(DbError::protocol(format!(
                    "unknown operation log record kind: {record_kind}"
                )));
            }
        }
        offset += length;
    }

    Ok(DecodedLog {
        prepared_statements: prepared,
        prepared_order,
        committed,
        page_order,
        pages,
        before_seen,
        after_seen,
        distributed_order,
        distributed_states,
    })
}

struct DecodedPageImage {
    entry_id: LogEntryId,
    file_path: String,
    page_id: u64,
    bytes: Option<Vec<u8>>,
}
