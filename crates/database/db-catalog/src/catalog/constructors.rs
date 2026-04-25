impl Catalog {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            indexes: Arc::new(RwLock::new(HashMap::new())),
            stats: Arc::new(RwLock::new(OptimizerStats::default())),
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
        let stats = catalog.stats;

        Ok(Self {
            inner: Arc::new(RwLock::new(inner)),
            indexes: Arc::new(RwLock::new(indexes)),
            stats: Arc::new(RwLock::new(stats)),
            storage_path: Some(Arc::new(path)),
            io_lock: Arc::new(Mutex::new(())),
        })
    }
}
