use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use db_buffer::PageStore;
use db_catalog::TableDefinition;
use db_common::{DbError, Result};
use db_mvcc::{SYSTEM_TXN_ID, TxnState, VersionedRow};
use db_txn::{Transaction, TransactionManager};
use db_types::{Row, Value};

use crate::codec::{
    for_each_versioned_record, persist_versioned_records, read_versioned_records,
    serialize_versioned_row,
};

#[derive(Debug, Clone)]
pub struct RowStore {
    data_dir: Option<PathBuf>,
    io_lock: Arc<Mutex<()>>,
    memory_rows: Arc<RwLock<HashMap<String, Vec<VersionedRow>>>>,
}

impl RowStore {
    pub fn new() -> Self {
        Self {
            data_dir: None,
            io_lock: Arc::new(Mutex::new(())),
            memory_rows: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn new_on_disk(data_dir: impl Into<PathBuf>) -> Result<Self> {
        let data_dir = data_dir.into();
        fs::create_dir_all(&data_dir)?;
        Ok(Self {
            data_dir: Some(data_dir),
            io_lock: Arc::new(Mutex::new(())),
            memory_rows: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub fn create_table(&self, table: &TableDefinition) -> Result<()> {
        if let Some(path) = self.table_path(&table.name) {
            let _ = PageStore::open(path)?;
        } else {
            let mut rows = self
                .memory_rows
                .write()
                .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
            rows.entry(table.name.clone()).or_default();
        }
        Ok(())
    }

    pub fn insert(&self, table: &TableDefinition, values: Vec<Value>) -> Result<u64> {
        self.insert_txn(
            table,
            values,
            Transaction { id: SYSTEM_TXN_ID, state: TxnState::Committed },
        )
    }

    pub fn insert_txn(
        &self,
        table: &TableDefinition,
        values: Vec<Value>,
        txn: Transaction,
    ) -> Result<u64> {
        if values.len() != table.columns.len() {
            return Err(DbError::invalid_input(format!(
                "table '{}' expects {} values but received {}",
                table.name,
                table.columns.len(),
                values.len()
            )));
        }

        let row = VersionedRow { created_by: txn.id, deleted_by: None, row: Row { values } };

        match self.table_path(&table.name) {
            Some(path) => {
                let _guard = self
                    .io_lock
                    .lock()
                    .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
                let store = PageStore::open(path)?;
                let row_id = store.read_all_records()?.len() as u64 + 1;
                store.append_record(&serialize_versioned_row(&row))?;
                Ok(row_id)
            }
            None => {
                let mut rows = self
                    .memory_rows
                    .write()
                    .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
                let table_rows = rows.entry(table.name.clone()).or_default();
                table_rows.push(row);
                Ok(table_rows.len() as u64)
            }
        }
    }

    pub fn scan(&self, table: &TableDefinition) -> Result<Vec<Row>> {
        self.scan_txn(table, Transaction { id: SYSTEM_TXN_ID, state: TxnState::Committed }, None)
    }

    pub fn scan_txn_with_row_ids(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
    ) -> Result<Vec<(u64, Row)>> {
        let states = transaction_states(transactions)?;

        match self.table_path(&table.name) {
            Some(path) => {
                let _guard = self
                    .io_lock
                    .lock()
                    .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
                let store = PageStore::open(path)?;
                read_versioned_records(&store)?.into_iter().enumerate().try_fold(
                    Vec::new(),
                    |mut visible, (index, row)| {
                        if row.is_visible_to(txn.id, |txn_id| state_from_snapshot(&states, txn_id))
                        {
                            visible.push((index as u64 + 1, row.row));
                        }
                        Ok(visible)
                    },
                )
            }
            None => {
                let rows = self
                    .memory_rows
                    .read()
                    .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
                Ok(rows
                    .get(&table.name)
                    .into_iter()
                    .flat_map(|table_rows| table_rows.iter().enumerate())
                    .filter(|(_, row)| {
                        row.is_visible_to(txn.id, |txn_id| state_from_snapshot(&states, txn_id))
                    })
                    .map(|(index, row)| (index as u64 + 1, row.row.clone()))
                    .collect())
            }
        }
    }

    pub fn scan_txn_by_row_ids(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
        row_ids: &[u64],
    ) -> Result<Vec<(u64, Row)>> {
        let row_ids = row_ids.iter().copied().collect::<HashSet<_>>();
        Ok(self
            .scan_txn_with_row_ids(table, txn, transactions)?
            .into_iter()
            .filter(|(row_id, _)| row_ids.contains(row_id))
            .collect())
    }

    pub fn scan_txn(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
    ) -> Result<Vec<Row>> {
        let states = transaction_states(transactions)?;

        match self.table_path(&table.name) {
            Some(path) => {
                let _guard = self
                    .io_lock
                    .lock()
                    .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
                let store = PageStore::open(path)?;
                read_versioned_records(&store)?.into_iter().try_fold(
                    Vec::new(),
                    |mut visible, row| {
                        if row.is_visible_to(txn.id, |txn_id| state_from_snapshot(&states, txn_id))
                        {
                            visible.push(row.row);
                        }
                        Ok(visible)
                    },
                )
            }
            None => {
                let rows = self
                    .memory_rows
                    .read()
                    .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
                Ok(rows
                    .get(&table.name)
                    .into_iter()
                    .flat_map(|table_rows| table_rows.iter())
                    .filter(|row| {
                        row.is_visible_to(txn.id, |txn_id| state_from_snapshot(&states, txn_id))
                    })
                    .map(|row| row.row.clone())
                    .collect())
            }
        }
    }

    pub fn delete_all(&self, table: &TableDefinition) -> Result<u64> {
        self.delete_all_txn(
            table,
            Transaction { id: SYSTEM_TXN_ID, state: TxnState::Committed },
            None,
        )
    }

    pub fn delete_all_txn(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
    ) -> Result<u64> {
        let states = transaction_states(transactions)?;

        if let Some(path) = self.table_path(&table.name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            let store = PageStore::open(path)?;
            let mut rows = read_versioned_records(&store)?;
            let affected_rows = mark_deleted_rows(&mut rows, txn.id, &states);
            persist_versioned_records(&store, &rows)?;
            Ok(affected_rows)
        } else {
            let mut rows = self
                .memory_rows
                .write()
                .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
            let affected_rows = rows
                .get_mut(&table.name)
                .map(|table_rows| mark_deleted_rows(table_rows, txn.id, &states))
                .unwrap_or(0);
            Ok(affected_rows)
        }
    }

    pub fn delete_where_txn<F>(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
        mut predicate: F,
    ) -> Result<u64>
    where
        F: FnMut(&Row) -> bool,
    {
        let states = transaction_states(transactions)?;

        if let Some(path) = self.table_path(&table.name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            let store = PageStore::open(path)?;
            let mut rows = read_versioned_records(&store)?;
            let affected_rows =
                mark_deleted_rows_matching(&mut rows, txn.id, &states, &mut predicate);
            persist_versioned_records(&store, &rows)?;
            Ok(affected_rows)
        } else {
            let mut rows = self
                .memory_rows
                .write()
                .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
            let affected_rows = rows
                .get_mut(&table.name)
                .map(|table_rows| {
                    mark_deleted_rows_matching(table_rows, txn.id, &states, &mut predicate)
                })
                .unwrap_or(0);
            Ok(affected_rows)
        }
    }

    pub fn delete_row_ids_txn(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
        row_ids: &[u64],
    ) -> Result<u64> {
        let row_ids = row_ids.iter().copied().collect::<HashSet<_>>();
        let states = transaction_states(transactions)?;

        if let Some(path) = self.table_path(&table.name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            let store = PageStore::open(path)?;
            let mut rows = read_versioned_records(&store)?;
            let affected_rows = mark_deleted_row_ids(&mut rows, txn.id, &states, &row_ids);
            persist_versioned_records(&store, &rows)?;
            Ok(affected_rows)
        } else {
            let mut rows = self
                .memory_rows
                .write()
                .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
            let affected_rows = rows
                .get_mut(&table.name)
                .map(|table_rows| mark_deleted_row_ids(table_rows, txn.id, &states, &row_ids))
                .unwrap_or(0);
            Ok(affected_rows)
        }
    }

    pub fn replace_rows_txn(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
        replacements: &[(u64, Row)],
    ) -> Result<u64> {
        let states = transaction_states(transactions)?;
        let replacement_map = replacements.iter().cloned().collect::<HashMap<_, _>>();

        if let Some(path) = self.table_path(&table.name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            let store = PageStore::open(path)?;
            let mut rows = read_versioned_records(&store)?;
            let mut appended = Vec::new();
            let mut affected_rows = 0;
            for (index, row) in rows.iter_mut().enumerate() {
                let row_id = index as u64 + 1;
                let Some(replacement) = replacement_map.get(&row_id) else {
                    continue;
                };
                if !row.is_visible_to(txn.id, |id| state_from_snapshot(&states, id)) {
                    continue;
                }
                row.deleted_by = Some(txn.id);
                appended.push(VersionedRow {
                    created_by: txn.id,
                    deleted_by: None,
                    row: replacement.clone(),
                });
                affected_rows += 1;
            }
            rows.extend(appended);
            persist_versioned_records(&store, &rows)?;
            Ok(affected_rows)
        } else {
            let mut rows = self
                .memory_rows
                .write()
                .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
            let Some(table_rows) = rows.get_mut(&table.name) else {
                return Ok(0);
            };
            let mut appended = Vec::new();
            let mut affected_rows = 0;
            for (index, row) in table_rows.iter_mut().enumerate() {
                let row_id = index as u64 + 1;
                let Some(replacement) = replacement_map.get(&row_id) else {
                    continue;
                };
                if !row.is_visible_to(txn.id, |id| state_from_snapshot(&states, id)) {
                    continue;
                }
                row.deleted_by = Some(txn.id);
                appended.push(VersionedRow {
                    created_by: txn.id,
                    deleted_by: None,
                    row: replacement.clone(),
                });
                affected_rows += 1;
            }
            table_rows.extend(appended);
            Ok(affected_rows)
        }
    }

    pub fn reset_storage(&self) -> Result<()> {
        let Some(root) = &self.data_dir else {
            return Ok(());
        };

        if root.exists() {
            for entry in fs::read_dir(root)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    fs::remove_file(entry.path())?;
                }
            }
        }
        let mut rows = self
            .memory_rows
            .write()
            .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
        rows.clear();
        Ok(())
    }

    pub fn vacuum_table(
        &self,
        table: &TableDefinition,
        transactions: &TransactionManager,
    ) -> Result<VacuumStats> {
        let states = transaction_states(Some(transactions))?;
        if let Some(path) = self.table_path(&table.name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            return vacuum_records_atomic(&path, &states);
        }

        let mut rows = self
            .memory_rows
            .write()
            .map_err(|_| DbError::invalid_state("rowstore memory lock poisoned"))?;
        let Some(table_rows) = rows.get_mut(&table.name) else {
            return Ok(VacuumStats::default());
        };
        let original = std::mem::take(table_rows);
        let (survivors, stats) = vacuum_rows(original, &states);
        *table_rows = survivors;
        Ok(stats)
    }

    pub fn path_is_persistent(&self) -> bool {
        self.data_dir.is_some()
    }

    fn table_path(&self, table_name: &str) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|root| root.join(format!("{table_name}.pages")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VacuumStats {
    pub scanned_versions: usize,
    pub removed_versions: usize,
    pub cleared_rolled_back_deletes: usize,
}

impl Default for RowStore {
    fn default() -> Self {
        Self::new()
    }
}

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
