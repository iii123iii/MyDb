#[derive(Debug, Clone)]
pub struct RowStore {
    data_dir: Option<PathBuf>,
    io_lock: Arc<Mutex<()>>,
    memory_rows: Arc<DashMap<String, Arc<RwLock<Vec<VersionedRow>>>>>,
}

