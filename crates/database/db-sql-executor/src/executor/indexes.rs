impl SqlExecutor {
    fn lookup_index(&self, index_name: &str) -> Result<Option<BTreeIndex>> {
        let indexes = self
            .indexes
            .read()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        Ok(indexes.get(index_name).cloned())
    }

    pub fn rebuild_all_indexes(&self) -> Result<IndexRebuildStats> {
        let mut rebuilt = 0;
        let mut rows_indexed = 0;
        for table in self.catalog.table_names()? {
            let definition = self.catalog.get_table(&table)?;
            let stats = self.rebuild_table_indexes(
                &definition,
                Transaction { id: 0, state: db_txn::TxnState::Committed },
            )?;
            rebuilt += stats.indexes_rebuilt;
            rows_indexed += stats.rows_indexed;
        }
        Ok(IndexRebuildStats { indexes_rebuilt: rebuilt, rows_indexed })
    }

    pub fn rebuild_indexes_for_table(&self, table: &str) -> Result<IndexRebuildStats> {
        let definition = self.catalog.get_table(table)?;
        self.rebuild_table_indexes(
            &definition,
            Transaction { id: 0, state: db_txn::TxnState::Committed },
        )
    }

    fn remove_loaded_indexes(&self, indexes_to_remove: &[IndexDefinition]) -> Result<()> {
        let mut indexes = self
            .indexes
            .write()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        for index in indexes_to_remove {
            indexes.remove(&index.name);
        }
        Ok(())
    }

    fn insert_indexes(
        &self,
        definition: &TableDefinition,
        row_id: u64,
        txn: Transaction,
    ) -> Result<()> {
        let Some((_, row)) = self
            .rowstore
            .scan_txn_by_row_ids(definition, txn, Some(&self.transactions), &[row_id])?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        for index in self.catalog.indexes_for_table(&definition.name)? {
            let value = index_value(definition, &row, &index.column)?;
            self.ensure_index_loaded(&index)?.insert(&value, row_id)?;
        }
        Ok(())
    }

    fn insert_index_values(
        &self,
        definition: &TableDefinition,
        row_id: u64,
        row: &Row,
    ) -> Result<()> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            let value = index_value(definition, row, &index.column)?;
            self.ensure_index_loaded(&index)?.insert(&value, row_id)?;
        }
        Ok(())
    }

    fn remove_indexes_for_rows(
        &self,
        definition: &TableDefinition,
        rows: &[(u64, Row)],
    ) -> Result<()> {
        for (row_id, row) in rows {
            self.remove_indexes_for_row(definition, *row_id, row)?;
        }
        Ok(())
    }

    fn remove_indexes_for_row(
        &self,
        definition: &TableDefinition,
        row_id: u64,
        row: &Row,
    ) -> Result<()> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            let value = index_value(definition, row, &index.column)?;
            self.ensure_index_loaded(&index)?.remove(&value, row_id)?;
        }
        Ok(())
    }

    fn rebuild_index(
        &self,
        index: &IndexDefinition,
        txn: Transaction,
    ) -> Result<IndexRebuildStats> {
        let definition = self.catalog.get_table(&index.table)?;
        let rows =
            self.rowstore.scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?;
        validate_unique_rows(index, &definition, &rows)?;
        let rows_indexed = rows.len();
        rebuild_index_values(&self.ensure_index_loaded(index)?, &definition, rows, &index.column)?;
        Ok(IndexRebuildStats { indexes_rebuilt: 1, rows_indexed })
    }

    fn rebuild_table_indexes(
        &self,
        definition: &TableDefinition,
        txn: Transaction,
    ) -> Result<IndexRebuildStats> {
        let rows =
            self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?;
        let rows_indexed = rows.len();
        let mut indexes_rebuilt = 0;
        for index in self.catalog.indexes_for_table(&definition.name)? {
            validate_unique_rows(&index, definition, &rows)?;
            rebuild_index_values(
                &self.ensure_index_loaded(&index)?,
                definition,
                rows.clone(),
                &index.column,
            )?;
            indexes_rebuilt += 1;
        }
        Ok(IndexRebuildStats { indexes_rebuilt, rows_indexed })
    }

    fn validate_unique_constraints(
        &self,
        definition: &TableDefinition,
        replacing_row_id: Option<u64>,
        values: &[Value],
        txn: Transaction,
    ) -> Result<()> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            if !index.unique {
                continue;
            }
            let value = index_value(definition, &Row { values: values.to_vec() }, &index.column)?;
            if matches!(value, Value::Null) {
                continue;
            }
            let rows =
                self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?;
            for (row_id, row) in rows {
                if replacing_row_id == Some(row_id) {
                    continue;
                }
                if index_value(definition, &row, &index.column)? == value {
                    return Err(DbError::invalid_input(format!(
                        "unique index '{}' violation on {}.{}",
                        index.name, definition.name, index.column
                    )));
                }
            }
        }
        Ok(())
    }

    fn validate_unique_update_batch(
        &self,
        definition: &TableDefinition,
        updates: &[(u64, Row)],
        txn: Transaction,
    ) -> Result<()> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            if !index.unique {
                continue;
            }

            let visible_rows =
                self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?;
            let mut existing = HashMap::<IndexKey, u64>::new();
            for (row_id, row) in visible_rows {
                let value = index_value(definition, &row, &index.column)?;
                if !matches!(value, Value::Null) {
                    existing.insert(IndexKey::from(&value), row_id);
                }
            }

            let mut batch_values = HashMap::<IndexKey, u64>::new();
            for (row_id, row) in updates {
                let value = index_value(definition, row, &index.column)?;
                if matches!(value, Value::Null) {
                    continue;
                }
                let key = IndexKey::from(&value);
                if let Some(existing_row_id) = existing.get(&key)
                    && existing_row_id != row_id
                {
                    return Err(DbError::invalid_input(format!(
                        "unique index '{}' violation on {}.{}",
                        index.name, definition.name, index.column
                    )));
                }
                if let Some(previous_row_id) = batch_values.insert(key, *row_id)
                    && previous_row_id != *row_id
                {
                    return Err(DbError::invalid_input(format!(
                        "unique index '{}' violation on {}.{}",
                        index.name, definition.name, index.column
                    )));
                }
            }
        }
        Ok(())
    }

}
