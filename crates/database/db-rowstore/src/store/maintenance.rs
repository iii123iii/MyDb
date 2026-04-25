impl RowStore {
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
        self.memory_rows.clear();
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

        let Some(table) = self.memory_rows.get(&table.name).map(|entry| entry.clone()) else {
            return Ok(VacuumStats::default());
        };
        let mut table_rows =
            table.write().map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
        let original = std::mem::take(&mut *table_rows);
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

    fn memory_table(&self, table_name: &str) -> Arc<RwLock<Vec<VersionedRow>>> {
        self.memory_rows
            .entry(table_name.to_string())
            .or_insert_with(|| Arc::new(RwLock::new(Vec::new())))
            .clone()
    }
}
