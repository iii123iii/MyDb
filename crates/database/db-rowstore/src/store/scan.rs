impl RowStore {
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
                let table = self.memory_table(&table.name);
                let table_rows = table
                    .read()
                    .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
                Ok(table_rows
                    .iter()
                    .enumerate()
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
                let table = self.memory_table(&table.name);
                let table_rows = table
                    .read()
                    .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
                Ok(table_rows
                    .iter()
                    .filter(|row| {
                        row.is_visible_to(txn.id, |txn_id| state_from_snapshot(&states, txn_id))
                    })
                    .map(|row| row.row.clone())
                    .collect())
            }
        }
    }
}
