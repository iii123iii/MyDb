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

    pub fn load_or_rebuild_all_indexes(&self) -> Result<IndexRecoveryStats> {
        let started = std::time::Instant::now();
        let mut stats = IndexRecoveryStats {
            format_version: INDEX_SNAPSHOT_FORMAT_VERSION,
            mode: if self.index_dir.is_some() {
                "snapshot".to_string()
            } else {
                "memory".to_string()
            },
            ..IndexRecoveryStats::default()
        };

        if self.index_dir.is_none() {
            let rebuild = self.rebuild_all_indexes()?;
            stats.fallback_rebuilds = rebuild.indexes_rebuilt;
            stats.rows_indexed = rebuild.rows_indexed;
            self.set_index_recovery_stats(stats.clone())?;
            db_observability::index_rebuild_observed(started.elapsed().as_millis() as u64);
            return Ok(stats);
        }

        for table in self.catalog.table_names()? {
            let definition = self.catalog.get_table(&table)?;
            for index in self.catalog.indexes_for_table(&definition.name)? {
                match self.load_index_snapshot(&index) {
                    Ok(snapshot) => {
                        stats.snapshots_loaded += 1;
                        stats.rows_indexed += snapshot.row_ids;
                        stats.bytes_loaded += snapshot.bytes;
                    }
                    Err(_) => {
                        stats.errors += 1;
                        if self.index_dirty_marker_path(&index).is_ok_and(|path| path.exists()) {
                            stats.dirty_marker_rebuilds += 1;
                        }
                        let rebuild = self.rebuild_index(&index, Transaction {
                            id: 0,
                            state: db_txn::TxnState::Committed,
                        })?;
                        self.mark_index_dirty(&index)?;
                        stats.fallback_rebuilds += rebuild.indexes_rebuilt;
                        stats.rows_indexed += rebuild.rows_indexed;
                    }
                }
            }
        }

        let persisted = self.checkpoint_dirty_indexes()?;
        stats.snapshots_persisted += persisted.snapshots_persisted;
        stats.bytes_persisted += persisted.bytes_persisted;
        stats.index_checkpoints += persisted.index_checkpoints;
        stats.pending_dirty_indexes = self.pending_dirty_index_count()?;
        self.set_index_recovery_stats(stats.clone())?;
        db_observability::index_load_observed(started.elapsed().as_millis() as u64);
        if stats.errors > 0 {
            db_observability::index_recovery_error_observed(stats.errors as u64);
        }
        Ok(stats)
    }

    pub fn index_recovery_stats(&self) -> Result<IndexRecoveryStats> {
        let pending = self.pending_dirty_index_count()?;
        self.index_recovery
            .read()
            .map(|stats| {
                let mut stats = stats.clone();
                stats.pending_dirty_indexes = pending;
                stats
            })
            .map_err(|_| DbError::invalid_state("index recovery stats lock poisoned"))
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
            self.remove_index_snapshot(index)?;
            self.clear_index_dirty(index)?;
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
            self.mark_index_dirty(&index)?;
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
            self.mark_index_dirty(&index)?;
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
            self.mark_index_dirty(&index)?;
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
        self.mark_index_dirty(index)?;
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
            self.mark_index_dirty(&index)?;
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

    fn mark_table_indexes_dirty(&self, definition: &TableDefinition) -> Result<()> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            self.mark_index_dirty(&index)?;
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

impl SqlExecutor {
    fn load_index_snapshot(&self, index: &IndexDefinition) -> Result<db_index::IndexSnapshotStats> {
        let dirty_path = self.index_dirty_marker_path(index)?;
        if dirty_path.exists() {
            return Err(DbError::invalid_state("index snapshot has a dirty marker"));
        }
        let path = self.index_snapshot_path(index)?;
        let (loaded, stats) = BTreeIndex::load_from_snapshot(&path)?;
        let mut indexes = self
            .indexes
            .write()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        indexes.insert(index.name.clone(), loaded);
        Ok(stats)
    }

    pub fn checkpoint_dirty_indexes(&self) -> Result<IndexRecoveryStats> {
        let mut stats = IndexRecoveryStats {
            format_version: INDEX_SNAPSHOT_FORMAT_VERSION,
            mode: if self.index_dir.is_some() {
                "snapshot".to_string()
            } else {
                "memory".to_string()
            },
            ..IndexRecoveryStats::default()
        };
        if self.index_dir.is_none() {
            return Ok(stats);
        }
        let dirty_names = self
            .dirty_indexes
            .read()
            .map_err(|_| DbError::invalid_state("dirty index registry lock poisoned"))?
            .clone();
        if dirty_names.is_empty() {
            return Ok(stats);
        }
        let indexes = self
            .indexes
            .read()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?
            .clone();
        for index in self.catalog.indexes()? {
            if !dirty_names.contains(&index.name) {
                continue;
            }
            let Some(loaded) = indexes.get(&index.name) else {
                continue;
            };
            let snapshot = loaded.save_snapshot(&self.index_snapshot_path(&index)?)?;
            stats.snapshots_persisted += 1;
            stats.bytes_persisted += snapshot.bytes;
            self.clear_index_dirty(&index)?;
        }
        if stats.snapshots_persisted > 0 {
            stats.index_checkpoints = 1;
            db_observability::index_checkpoint_observed(stats.bytes_persisted);
        }
        stats.pending_dirty_indexes = self.pending_dirty_index_count()?;
        self.merge_index_recovery_stats(&stats)?;
        Ok(stats)
    }

    fn index_snapshot_path(&self, index: &IndexDefinition) -> Result<PathBuf> {
        let Some(index_dir) = &self.index_dir else {
            return Err(DbError::invalid_state("index snapshots are not configured"));
        };
        Ok(index_dir.join(format!(
            "{}__{}.idx",
            sanitize_index_path_part(&index.table),
            sanitize_index_path_part(&index.name)
        )))
    }

    fn index_dirty_marker_path(&self, index: &IndexDefinition) -> Result<PathBuf> {
        let Some(index_dir) = &self.index_dir else {
            return Err(DbError::invalid_state("index snapshots are not configured"));
        };
        Ok(index_dir.join(format!(
            "{}__{}.dirty",
            sanitize_index_path_part(&index.table),
            sanitize_index_path_part(&index.name)
        )))
    }

    fn mark_index_dirty(&self, index: &IndexDefinition) -> Result<()> {
        if self.index_dir.is_none() {
            return Ok(());
        }
        let marker = self.index_dirty_marker_path(index)?;
        if let Some(parent) = marker.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if !marker.exists() {
            std::fs::write(&marker, b"dirty\n")?;
            if let Some(parent) = marker.parent()
                && let Ok(dir) = std::fs::OpenOptions::new().read(true).open(parent)
            {
                let _ = dir.sync_data();
            }
        }
        self.dirty_indexes
            .write()
            .map_err(|_| DbError::invalid_state("dirty index registry lock poisoned"))?
            .insert(index.name.clone());
        Ok(())
    }

    fn clear_index_dirty(&self, index: &IndexDefinition) -> Result<()> {
        if self.index_dir.is_some() {
            let marker = self.index_dirty_marker_path(index)?;
            if marker.exists() {
                std::fs::remove_file(&marker)?;
                if let Some(parent) = marker.parent()
                    && let Ok(dir) = std::fs::OpenOptions::new().read(true).open(parent)
                {
                    let _ = dir.sync_data();
                }
            }
        }
        self.dirty_indexes
            .write()
            .map_err(|_| DbError::invalid_state("dirty index registry lock poisoned"))?
            .remove(&index.name);
        Ok(())
    }

    fn pending_dirty_index_count(&self) -> Result<usize> {
        Ok(self
            .dirty_indexes
            .read()
            .map_err(|_| DbError::invalid_state("dirty index registry lock poisoned"))?
            .len())
    }

    fn remove_index_snapshot(&self, index: &IndexDefinition) -> Result<()> {
        if self.index_dir.is_none() {
            return Ok(());
        }
        let path = self.index_snapshot_path(index)?;
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    fn set_index_recovery_stats(&self, stats: IndexRecoveryStats) -> Result<()> {
        *self
            .index_recovery
            .write()
            .map_err(|_| DbError::invalid_state("index recovery stats lock poisoned"))? = stats;
        Ok(())
    }

    fn merge_index_recovery_stats(&self, update: &IndexRecoveryStats) -> Result<()> {
        let mut stats = self
            .index_recovery
            .write()
            .map_err(|_| DbError::invalid_state("index recovery stats lock poisoned"))?;
        stats.format_version = update.format_version;
        stats.mode = update.mode.clone();
        stats.snapshots_persisted += update.snapshots_persisted;
        stats.bytes_persisted += update.bytes_persisted;
        stats.index_checkpoints += update.index_checkpoints;
        stats.pending_dirty_indexes = update.pending_dirty_indexes;
        Ok(())
    }
}

fn sanitize_index_path_part(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' { ch } else { '_' })
        .collect()
}
