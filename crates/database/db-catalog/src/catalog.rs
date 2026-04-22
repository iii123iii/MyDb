use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use db_common::{DbError, Result};

use crate::codec::{decode_catalog, encode_catalog};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDefinition {
    pub name: String,
    pub columns: Vec<db_types::ColumnSchema>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDefinition {
    pub name: String,
    pub table: String,
    pub column: String,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    inner: Arc<RwLock<HashMap<String, TableDefinition>>>,
    indexes: Arc<RwLock<HashMap<String, IndexDefinition>>>,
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
            indexes: Arc::new(RwLock::new(HashMap::new())),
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
        let catalog = decode_catalog(&bytes)?;
        let inner = catalog.tables.into_iter().map(|table| (table.name.clone(), table)).collect();
        let indexes =
            catalog.indexes.into_iter().map(|index| (index.name.clone(), index)).collect();

        Ok(Self {
            inner: Arc::new(RwLock::new(inner)),
            indexes: Arc::new(RwLock::new(indexes)),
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
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        self.persist_catalog(&guard, &indexes)?;
        Ok(())
    }

    pub fn create_index(&self, index: IndexDefinition) -> Result<()> {
        let tables =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let table = tables
            .get(&index.table)
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{}'", index.table)))?;
        if !table.columns.iter().any(|column| column.name.eq_ignore_ascii_case(&index.column)) {
            return Err(DbError::invalid_input(format!(
                "unknown index column '{}.{}'",
                index.table, index.column
            )));
        }
        let mut indexes =
            self.indexes.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if indexes.contains_key(&index.name) {
            return Err(DbError::invalid_input(format!("index '{}' already exists", index.name)));
        }
        indexes.insert(index.name.clone(), index);
        self.persist_catalog(&tables, &indexes)?;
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

    pub fn find_index(&self, table: &str, column: &str) -> Result<Option<IndexDefinition>> {
        Ok(self
            .indexes_for_table(table)?
            .into_iter()
            .find(|index| index.column.eq_ignore_ascii_case(column)))
    }

    pub fn snapshot_bytes(&self) -> Result<Vec<u8>> {
        let guard =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        encode_catalog(guard.values(), indexes.values())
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
        self.persist_catalog(&guard, &indexes)?;
        Ok(catalog.tables)
    }

    fn persist_catalog(
        &self,
        tables: &HashMap<String, TableDefinition>,
        indexes: &HashMap<String, IndexDefinition>,
    ) -> Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };

        let _guard =
            self.io_lock.lock().map_err(|_| DbError::invalid_state("catalog io lock poisoned"))?;
        let bytes = encode_catalog(tables.values(), indexes.values())?;
        let mut file = OpenOptions::new().write(true).truncate(true).open(path.as_path())?;
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }
}
