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
