fn transaction_states(transactions: Option<&TransactionManager>) -> Result<HashMap<u64, TxnState>> {
    match transactions {
        Some(transactions) => transactions.snapshot_states(),
        None => Ok(HashMap::new()),
    }
}

fn state_from_snapshot(states: &HashMap<u64, TxnState>, txn_id: u64) -> TxnState {
    if txn_id == SYSTEM_TXN_ID {
        return TxnState::Committed;
    }

    states.get(&txn_id).copied().unwrap_or(TxnState::Committed)
}

fn mark_deleted_rows(
    rows: &mut [VersionedRow],
    txn_id: u64,
    states: &HashMap<u64, TxnState>,
) -> u64 {
    mark_deleted_rows_matching(rows, txn_id, states, |_| true)
}

fn mark_deleted_rows_matching<F>(
    rows: &mut [VersionedRow],
    txn_id: u64,
    states: &HashMap<u64, TxnState>,
    mut predicate: F,
) -> u64
where
    F: FnMut(&Row) -> bool,
{
    let mut affected_rows = 0;

    for row in rows {
        if !row.is_visible_to(txn_id, |id| state_from_snapshot(states, id)) {
            continue;
        }
        if !predicate(&row.row) {
            continue;
        }

        let can_replace_delete = row.deleted_by.is_none_or(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::RolledBack)
        });
        if !can_replace_delete {
            continue;
        }

        row.deleted_by = Some(txn_id);
        affected_rows += 1;
    }

    affected_rows
}

fn mark_deleted_row_ids(
    rows: &mut [VersionedRow],
    txn_id: u64,
    states: &HashMap<u64, TxnState>,
    row_ids: &HashSet<u64>,
) -> u64 {
    let mut affected_rows = 0;
    for (index, row) in rows.iter_mut().enumerate() {
        let row_id = index as u64 + 1;
        if !row_ids.contains(&row_id) {
            continue;
        }
        if !row.is_visible_to(txn_id, |id| state_from_snapshot(states, id)) {
            continue;
        }
        let can_replace_delete = row.deleted_by.is_none_or(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::RolledBack)
        });
        if !can_replace_delete {
            continue;
        }
        row.deleted_by = Some(txn_id);
        affected_rows += 1;
    }
    affected_rows
}

fn vacuum_rows(
    rows: Vec<VersionedRow>,
    states: &HashMap<u64, TxnState>,
) -> (Vec<VersionedRow>, VacuumStats) {
    let mut stats = VacuumStats { scanned_versions: rows.len(), ..VacuumStats::default() };
    let mut survivors = Vec::with_capacity(rows.len());
    for mut row in rows {
        if matches!(state_from_snapshot(states, row.created_by), TxnState::RolledBack) {
            stats.removed_versions += 1;
            continue;
        }
        if row.deleted_by.is_some_and(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::RolledBack)
        }) {
            row.deleted_by = None;
            stats.cleared_rolled_back_deletes += 1;
        }
        if row.deleted_by.is_some_and(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::Committed)
        }) {
            stats.removed_versions += 1;
            continue;
        }
        survivors.push(row);
    }
    (survivors, stats)
}

fn vacuum_records_atomic(
    path: &std::path::Path,
    states: &HashMap<u64, TxnState>,
) -> Result<VacuumStats> {
    let source = PageStore::open(path)?;
    let tmp_path = path.with_extension("pages.vacuum.tmp");
    let _ = fs::remove_file(&tmp_path);
    let tmp_store = PageStore::open(&tmp_path)?;
    let mut stats = VacuumStats::default();

    for_each_versioned_record(&source, |mut row| {
        stats.scanned_versions += 1;
        if matches!(state_from_snapshot(states, row.created_by), TxnState::RolledBack) {
            stats.removed_versions += 1;
            return Ok(());
        }
        if row.deleted_by.is_some_and(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::RolledBack)
        }) {
            row.deleted_by = None;
            stats.cleared_rolled_back_deletes += 1;
        }
        if row.deleted_by.is_some_and(|deleted_by| {
            matches!(state_from_snapshot(states, deleted_by), TxnState::Committed)
        }) {
            stats.removed_versions += 1;
            return Ok(());
        }
        tmp_store.append_record(&serialize_versioned_row(&row))?;
        Ok(())
    })?;

    if stats.removed_versions > 0 || stats.cleared_rolled_back_deletes > 0 {
        fs::rename(&tmp_path, path)?;
        if let Some(parent) = path.parent()
            && let Ok(dir) = OpenOptions::new().read(true).open(parent)
        {
            let _ = dir.sync_data();
        }
    } else {
        let _ = fs::remove_file(&tmp_path);
    }
    Ok(stats)
}
