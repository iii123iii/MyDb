use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use db_common::{DbError, Result};

use crate::codec::{decode_tables, encode_tables};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDefinition {
    pub name: String,
    pub columns: Vec<db_types::ColumnSchema>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    inner: Arc<RwLock<HashMap<String, TableDefinition>>>,
    storage_path: Option<Arc<PathBuf>>,
    io_lock: Arc<Mutex<()>>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::new()
    }
}

impl Catalog {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            storage_path: None,
            io_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn new_on_disk(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ =
            OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path)?;

        let mut bytes = Vec::new();
        File::open(&path)?.read_to_end(&mut bytes)?;
        let tables = decode_tables(&bytes)?;
        let inner = tables.into_iter().map(|table| (table.name.clone(), table)).collect();

        Ok(Self {
            inner: Arc::new(RwLock::new(inner)),
            storage_path: Some(Arc::new(path)),
            io_lock: Arc::new(Mutex::new(())),
        })
    }

    pub fn create_table(&self, table: TableDefinition) -> Result<()> {
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if guard.contains_key(&table.name) {
            return Err(DbError::invalid_input(format!("table '{}' already exists", table.name)));
        }
        guard.insert(table.name.clone(), table);
        self.persist_tables(&guard)?;
        Ok(())
    }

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

    pub fn snapshot_bytes(&self) -> Result<Vec<u8>> {
        let guard =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        encode_tables(guard.values())
    }

    pub fn load_snapshot_bytes(&self, bytes: &[u8]) -> Result<Vec<TableDefinition>> {
        let tables = decode_tables(bytes)?;
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        guard.clear();
        for table in &tables {
            guard.insert(table.name.clone(), table.clone());
        }
        self.persist_tables(&guard)?;
        Ok(tables)
    }

    fn persist_tables(&self, tables: &HashMap<String, TableDefinition>) -> Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };

        let _guard =
            self.io_lock.lock().map_err(|_| DbError::invalid_state("catalog io lock poisoned"))?;
        let bytes = encode_tables(tables.values())?;
        let mut file = OpenOptions::new().write(true).truncate(true).open(path.as_path())?;
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }
}
