impl RowStore {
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
            let table = self.memory_table(&table.name);
            let mut table_rows = table
                .write()
                .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
            let affected_rows = mark_deleted_rows(&mut table_rows, txn.id, &states);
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
            let table = self.memory_table(&table.name);
            let mut table_rows = table
                .write()
                .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
            let affected_rows =
                mark_deleted_rows_matching(&mut table_rows, txn.id, &states, &mut predicate);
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
            let table = self.memory_table(&table.name);
            let mut table_rows = table
                .write()
                .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
            let affected_rows = mark_deleted_row_ids(&mut table_rows, txn.id, &states, &row_ids);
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
        Ok(self.replace_rows_txn_detailed(table, txn, transactions, replacements)?.len() as u64)
    }

    pub fn replace_rows_txn_detailed(
        &self,
        table: &TableDefinition,
        txn: Transaction,
        transactions: Option<&TransactionManager>,
        replacements: &[(u64, Row)],
    ) -> Result<Vec<RowReplacement>> {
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
            let mut replaced = Vec::new();
            let base_len = rows.len() as u64;
            for (index, row) in rows.iter_mut().enumerate() {
                let row_id = index as u64 + 1;
                let Some(replacement) = replacement_map.get(&row_id) else {
                    continue;
                };
                if !row.is_visible_to(txn.id, |id| state_from_snapshot(&states, id)) {
                    continue;
                }
                row.deleted_by = Some(txn.id);
                let new_row_id = base_len + appended.len() as u64 + 1;
                replaced.push(RowReplacement {
                    old_row_id: row_id,
                    old_row: row.row.clone(),
                    new_row_id,
                    new_row: replacement.clone(),
                });
                appended.push(VersionedRow {
                    created_by: txn.id,
                    deleted_by: None,
                    row: replacement.clone(),
                });
            }
            rows.extend(appended);
            persist_versioned_records(&store, &rows)?;
            Ok(replaced)
        } else {
            let table = self.memory_table(&table.name);
            let mut table_rows = table
                .write()
                .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
            let mut appended = Vec::new();
            let mut replaced = Vec::new();
            let base_len = table_rows.len() as u64;
            for (index, row) in table_rows.iter_mut().enumerate() {
                let row_id = index as u64 + 1;
                let Some(replacement) = replacement_map.get(&row_id) else {
                    continue;
                };
                if !row.is_visible_to(txn.id, |id| state_from_snapshot(&states, id)) {
                    continue;
                }
                row.deleted_by = Some(txn.id);
                let new_row_id = base_len + appended.len() as u64 + 1;
                replaced.push(RowReplacement {
                    old_row_id: row_id,
                    old_row: row.row.clone(),
                    new_row_id,
                    new_row: replacement.clone(),
                });
                appended.push(VersionedRow {
                    created_by: txn.id,
                    deleted_by: None,
                    row: replacement.clone(),
                });
            }
            table_rows.extend(appended);
            Ok(replaced)
        }
    }

    pub fn add_column_txn(
        &self,
        old_table: &TableDefinition,
        new_table: &TableDefinition,
        value: Value,
        txn: Transaction,
    ) -> Result<u64> {
        if new_table.columns.len() != old_table.columns.len() + 1 {
            return Err(DbError::invalid_input("ADD COLUMN requires exactly one new column"));
        }
        let rows = self.scan_txn_with_row_ids(old_table, txn, None)?;
        let replacements = rows
            .into_iter()
            .map(|(row_id, mut row)| {
                row.values.push(value.clone());
                (row_id, row)
            })
            .collect::<Vec<_>>();
        self.replace_rows_txn(old_table, txn, None, &replacements)?;
        Ok(replacements.len() as u64)
    }

    pub fn drop_column_txn(
        &self,
        old_table: &TableDefinition,
        column_index: usize,
        txn: Transaction,
    ) -> Result<u64> {
        let rows = self.scan_txn_with_row_ids(old_table, txn, None)?;
        let replacements = rows
            .into_iter()
            .map(|(row_id, mut row)| {
                if column_index < row.values.len() {
                    row.values.remove(column_index);
                }
                (row_id, row)
            })
            .collect::<Vec<_>>();
        self.replace_rows_txn(old_table, txn, None, &replacements)?;
        Ok(replacements.len() as u64)
    }
}
