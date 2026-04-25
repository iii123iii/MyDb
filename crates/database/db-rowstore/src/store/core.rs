impl RowStore {
    pub fn new() -> Self {
        Self {
            data_dir: None,
            io_lock: Arc::new(Mutex::new(())),
            memory_rows: Arc::new(DashMap::new()),
        }
    }

    pub fn new_on_disk(data_dir: impl Into<PathBuf>) -> Result<Self> {
        let data_dir = data_dir.into();
        fs::create_dir_all(&data_dir)?;
        Ok(Self {
            data_dir: Some(data_dir),
            io_lock: Arc::new(Mutex::new(())),
            memory_rows: Arc::new(DashMap::new()),
        })
    }

    pub fn create_table(&self, table: &TableDefinition) -> Result<()> {
        if let Some(path) = self.table_path(&table.name) {
            let _ = PageStore::open(path)?;
        } else {
            self.memory_rows
                .entry(table.name.clone())
                .or_insert_with(|| Arc::new(RwLock::new(Vec::new())));
        }
        Ok(())
    }

    pub fn drop_table(&self, table_name: &str) -> Result<()> {
        if let Some(path) = self.table_path(table_name) {
            let _guard = self
                .io_lock
                .lock()
                .map_err(|_| DbError::invalid_state("rowstore io lock poisoned"))?;
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        } else {
            self.memory_rows.remove(table_name);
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
                let row_id = store.record_count()? as u64 + 1;
                store.append_record(&serialize_versioned_row(&row))?;
                Ok(row_id)
            }
            None => {
                let table = self.memory_table(&table.name);
                let mut table_rows = table
                    .write()
                    .map_err(|_| DbError::invalid_state("rowstore table lock poisoned"))?;
                table_rows.push(row);
                Ok(table_rows.len() as u64)
            }
        }
    }

}
