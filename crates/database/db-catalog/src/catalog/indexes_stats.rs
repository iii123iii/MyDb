impl Catalog {
    pub fn get_table(&self, name: &str) -> Result<TableDefinition> {
        let guard =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        guard
            .get(name)
            .cloned()
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{name}'")))
    }

    pub fn table_names(&self) -> Result<Vec<String>> {
        let guard =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        Ok(guard.keys().cloned().collect())
    }

    pub fn get_index(&self, name: &str) -> Result<IndexDefinition> {
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        indexes
            .get(name)
            .cloned()
            .ok_or_else(|| DbError::invalid_input(format!("unknown index '{name}'")))
    }

    pub fn indexes_for_table(&self, table: &str) -> Result<Vec<IndexDefinition>> {
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        Ok(indexes
            .values()
            .filter(|index| index.table.eq_ignore_ascii_case(table))
            .cloned()
            .collect())
    }

    pub fn indexes(&self) -> Result<Vec<IndexDefinition>> {
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        Ok(indexes.values().cloned().collect())
    }

    pub fn find_index(&self, table: &str, column: &str) -> Result<Option<IndexDefinition>> {
        Ok(self.indexes_for_table(table)?.into_iter().find(|index| {
            index
                .column
                .split(',')
                .next()
                .map(str::trim)
                .map(|key| {
                    key.strip_prefix("lower(")
                        .and_then(|value| value.strip_suffix(')'))
                        .unwrap_or(key)
                })
                .is_some_and(|key| key.eq_ignore_ascii_case(column))
        }))
    }

    pub fn find_index_prefix(
        &self,
        table: &str,
        columns: &[String],
    ) -> Result<Option<IndexDefinition>> {
        if columns.is_empty() {
            return Ok(None);
        }
        Ok(self.indexes_for_table(table)?.into_iter().find(|index| {
            let keys = index_key_columns(&index.column);
            columns.len() <= keys.len()
                && columns
                    .iter()
                    .zip(keys.iter())
                    .all(|(column, key)| column.eq_ignore_ascii_case(key))
        }))
    }

    pub fn table_row_count(&self, table: &str) -> Result<Option<u64>> {
        let stats =
            self.stats.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        Ok(stats.tables.get(table).map(|stats| stats.row_count))
    }

    pub fn index_distinct_count(&self, index: &str, prefix_len: usize) -> Result<Option<u64>> {
        let stats =
            self.stats.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        Ok(stats
            .indexes
            .get(index)
            .and_then(|stats| stats.prefixes.iter().find(|prefix| prefix.prefix_len == prefix_len))
            .map(|prefix| prefix.distinct_count))
    }

    pub fn optimizer_stats(&self) -> Result<OptimizerStats> {
        self.stats
            .read()
            .map_err(|_| DbError::invalid_state("catalog lock poisoned"))
            .map(|stats| stats.clone())
    }

    pub fn replace_optimizer_stats(&self, stats: OptimizerStats) -> Result<()> {
        let tables =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let mut guard =
            self.stats.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        *guard = stats;
        drop(guard);
        self.persist_catalog(&tables, &indexes)
    }

    pub fn adjust_table_row_count(&self, table: &str, delta: i64) -> Result<()> {
        let tables =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let mut stats =
            self.stats.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let entry = stats.tables.entry(table.to_string()).or_default();
        entry.row_count = if delta.is_negative() {
            entry.row_count.saturating_sub(delta.unsigned_abs())
        } else {
            entry.row_count.saturating_add(delta as u64)
        };
        drop(stats);
        self.persist_catalog(&tables, &indexes)
    }

    pub fn snapshot_bytes(&self) -> Result<Vec<u8>> {
        let guard =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let stats =
            self.stats.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        encode_catalog(guard.values(), indexes.values(), &stats)
    }

    pub fn load_snapshot_bytes(&self, bytes: &[u8]) -> Result<Vec<TableDefinition>> {
        let catalog = decode_catalog(bytes)?;
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        guard.clear();
        for table in &catalog.tables {
            guard.insert(table.name.clone(), table.clone());
        }
        let mut indexes =
            self.indexes.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        indexes.clear();
        for index in &catalog.indexes {
            indexes.insert(index.name.clone(), index.clone());
        }
        let mut stats =
            self.stats.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        *stats = catalog.stats;
        self.persist_catalog(&guard, &indexes)?;
        Ok(catalog.tables)
    }
}
