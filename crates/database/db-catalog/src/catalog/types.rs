#[derive(Debug, Clone, PartialEq)]
pub struct TableDefinition {
    pub name: String,
    pub columns: Vec<db_types::ColumnSchema>,
    pub column_defaults: Vec<Option<db_types::Value>>,
    pub primary_key: Vec<String>,
}

fn index_key_columns(column: &str) -> Vec<String> {
    column
        .split(',')
        .map(str::trim)
        .map(|key| {
            key.strip_prefix("lower(")
                .and_then(|value| value.strip_suffix(')'))
                .unwrap_or(key)
                .to_string()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDefinition {
    pub name: String,
    pub table: String,
    pub column: String,
    pub unique: bool,
    pub kind: IndexKind,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptimizerStats {
    pub tables: HashMap<String, TableStats>,
    pub indexes: HashMap<String, IndexStats>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableStats {
    pub row_count: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexStats {
    pub row_count: u64,
    pub prefixes: Vec<IndexPrefixStats>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexPrefixStats {
    pub prefix_len: usize,
    pub distinct_count: u64,
    pub null_count: u64,
    pub min: Option<db_types::Value>,
    pub max: Option<db_types::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    Secondary,
    PrimaryKey,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    inner: Arc<RwLock<HashMap<String, TableDefinition>>>,
    indexes: Arc<RwLock<HashMap<String, IndexDefinition>>>,
    stats: Arc<RwLock<OptimizerStats>>,
    storage_path: Option<Arc<PathBuf>>,
    io_lock: Arc<Mutex<()>>,
}
