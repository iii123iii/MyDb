use std::collections::{HashMap, HashSet};

use db_common::{DbError, Result};

use crate::record::{
    DistributedTxnRole, DistributedTxnState, ENTRY_ID_SIZE, LogEntryId, PageDelta,
    PageRecoveryPlan, RECORD_COMMIT, RECORD_DISTRIBUTED_TXN_STATE, RECORD_PAGE_AFTER,
    RECORD_PAGE_BEFORE, RECORD_PREPARE,
};

#[derive(Debug, Default)]
pub(crate) struct DecodedLog {
    prepared_statements: HashMap<LogEntryId, String>,
    prepared_order: Vec<LogEntryId>,
    committed: HashSet<LogEntryId>,
    page_order: Vec<(LogEntryId, String, u64)>,
    pages: HashMap<(LogEntryId, String, u64), PageDelta>,
    before_seen: HashSet<(LogEntryId, String, u64)>,
    after_seen: HashSet<(LogEntryId, String, u64)>,
    distributed_order: Vec<[u8; ENTRY_ID_SIZE]>,
    distributed_states: HashMap<[u8; ENTRY_ID_SIZE], DistributedTxnState>,
}

impl DecodedLog {
    pub(crate) fn committed_statements(self) -> Vec<String> {
        let Self { mut prepared_statements, prepared_order, committed, .. } = self;
        prepared_order
            .into_iter()
            .filter(|entry_id| committed.contains(entry_id))
            .filter_map(|entry_id| prepared_statements.remove(&entry_id))
            .collect()
    }

    pub(crate) fn page_recovery_plan(self) -> PageRecoveryPlan {
        let Self {
            committed: committed_entries, page_order, pages, before_seen, after_seen, ..
        } = self;
        let mut committed = Vec::new();
        let mut uncommitted = Vec::new();
        for key in page_order {
            let Some(delta) = pages.get(&key).cloned() else {
                continue;
            };
            if committed_entries.contains(&delta.entry_id) {
                if after_seen.contains(&key) {
                    committed.push(delta);
                }
            } else if before_seen.contains(&key) {
                uncommitted.push(delta);
            }
        }
        PageRecoveryPlan { committed, uncommitted }
    }

    pub(crate) fn distributed_txn_states(self) -> Vec<DistributedTxnState> {
        let Self { distributed_order, distributed_states, .. } = self;
        distributed_order
            .into_iter()
            .filter_map(|distributed_id| distributed_states.get(&distributed_id).cloned())
            .collect()
    }

    pub(crate) fn committed_entries(self) -> HashSet<LogEntryId> {
        self.committed
    }
}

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

fn decode_distributed_txn_state(payload: &[u8]) -> Result<DistributedTxnState> {
    let mut offset = 0;
    let distributed_id = read_id(payload, &mut offset)?;
    let role = match read_u8(payload, &mut offset)? {
        1 => DistributedTxnRole::Coordinator,
        2 => DistributedTxnRole::Participant,
        _ => return Err(DbError::protocol("operation log distributed role is invalid")),
    };
    let sql = read_string(payload, &mut offset)?;
    let statement_entry_id = match read_u8(payload, &mut offset)? {
        0 => None,
        1 => Some(read_id(payload, &mut offset)?),
        _ => {
            return Err(DbError::protocol(
                "operation log distributed statement id flag is invalid",
            ));
        }
    };
    let local_applied = read_u8(payload, &mut offset)? != 0;
    let remote_nodes = read_u64_list(payload, &mut offset)?;
    let remote_applied = read_u64_list(payload, &mut offset)?;
    let completed = read_u8(payload, &mut offset)? != 0;
    Ok(DistributedTxnState {
        distributed_id,
        role,
        sql,
        statement_entry_id,
        local_applied,
        remote_nodes,
        remote_applied,
        completed,
    })
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| DbError::invalid_input("distributed transaction state string too large"))?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_u64_list(out: &mut Vec<u8>, values: &[u64]) -> Result<()> {
    let len = u32::try_from(values.len())
        .map_err(|_| DbError::invalid_input("distributed transaction node list too large"))?;
    out.extend_from_slice(&len.to_be_bytes());
    for value in values {
        out.extend_from_slice(&value.to_be_bytes());
    }
    Ok(())
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = (*offset)
        .checked_add(len)
        .ok_or_else(|| DbError::protocol("operation log offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("operation log ended unexpectedly"));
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

fn read_id(bytes: &[u8], offset: &mut usize) -> Result<[u8; ENTRY_ID_SIZE]> {
    let slice = read_slice(bytes, offset, ENTRY_ID_SIZE)?;
    let mut id = [0_u8; ENTRY_ID_SIZE];
    id.copy_from_slice(slice);
    Ok(id)
}

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol("operation log contains invalid UTF-8"))
}

fn read_u64_list(bytes: &[u8], offset: &mut usize) -> Result<Vec<u64>> {
    let count = read_u32(bytes, offset)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(read_u64(bytes, offset)?);
    }
    Ok(values)
}
