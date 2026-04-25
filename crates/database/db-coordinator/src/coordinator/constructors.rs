impl DatabaseCoordinator {
    pub fn new() -> Self {
        Self::new_with_topology(1, HashMap::new(), "admin".to_string(), "admin".to_string())
    }

    pub fn new_with_topology(
        local_node_id: u64,
        cluster_nodes: HashMap<u64, String>,
        auth_username: String,
        auth_password: String,
    ) -> Self {
        let rowstore = RowStore::new();
        let catalog = Catalog::new();
        let shard_map = shard_map_for_cluster(local_node_id, &cluster_nodes);
        Self {
            executor: SqlExecutor::new(catalog.clone(), rowstore.clone()),
            catalog,
            operation_log: None,
            rowstore,
            page_dir: None,
            distributed_txn_path: None,
            replica_log_path: None,
            state_lock: Arc::new(Mutex::new(())),
            shard_map,
            replica_groups: std::sync::Arc::new(Mutex::new(HashMap::new())),
            last_route: std::sync::Arc::new(RwLock::new(None)),
            local_node_id,
            cluster_nodes,
            auth_username,
            auth_password,
        }
    }

    pub fn with_storage(data_dir: impl AsRef<Path>) -> Result<Self> {
        Self::with_storage_and_topology(
            data_dir,
            1,
            HashMap::new(),
            "admin".to_string(),
            "admin".to_string(),
        )
    }

    pub fn with_storage_and_topology(
        data_dir: impl AsRef<Path>,
        local_node_id: u64,
        cluster_nodes: HashMap<u64, String>,
        auth_username: String,
        auth_password: String,
    ) -> Result<Self> {
        Self::with_storage_and_topology_and_index_dir(
            data_dir,
            local_node_id,
            cluster_nodes,
            auth_username,
            auth_password,
            None,
            true,
        )
    }

    pub fn with_storage_and_topology_and_index_dir(
        data_dir: impl AsRef<Path>,
        local_node_id: u64,
        cluster_nodes: HashMap<u64, String>,
        auth_username: String,
        auth_password: String,
        index_dir_override: Option<PathBuf>,
        index_snapshots_enabled: bool,
    ) -> Result<Self> {
        let data_dir = data_dir.as_ref();
        let operation_log = OperationLog::open(data_dir.join("operations.log"))?;
        let catalog = Catalog::new_on_disk(data_dir.join("catalog.meta"))?;
        let page_dir = data_dir.join("tables");
        let index_dir = index_dir_override.unwrap_or_else(|| data_dir.join("indexes"));
        let distributed_txn_path = data_dir.join("distributed_txns.bin");
        let replica_log_path = data_dir.join("replication.log");
        let rowstore = RowStore::new_on_disk(&page_dir)?;
        let shard_map = shard_map_for_cluster(local_node_id, &cluster_nodes);
        let coordinator = Self {
            executor: if index_snapshots_enabled {
                SqlExecutor::with_persistent_indexes(catalog.clone(), rowstore.clone(), index_dir)
            } else {
                SqlExecutor::new(catalog.clone(), rowstore.clone())
            },
            catalog,
            operation_log: Some(operation_log.clone()),
            rowstore,
            page_dir: Some(page_dir),
            distributed_txn_path: Some(distributed_txn_path),
            replica_log_path: Some(replica_log_path),
            state_lock: Arc::new(Mutex::new(())),
            shard_map,
            replica_groups: std::sync::Arc::new(Mutex::new(HashMap::new())),
            last_route: std::sync::Arc::new(RwLock::new(None)),
            local_node_id,
            cluster_nodes,
            auth_username,
            auth_password,
        };
        coordinator.recover()?;
        coordinator.restore_replica_groups()?;
        coordinator.recover_distributed_transactions()?;
        coordinator.reconcile_catalog_from_cluster()?;
        coordinator.load_or_rebuild_all_indexes()?;
        Ok(coordinator)
    }

    pub fn with_operation_log(path: impl Into<PathBuf>) -> Result<Self> {
        Self::with_operation_log_and_topology(
            path,
            1,
            HashMap::new(),
            "admin".to_string(),
            "admin".to_string(),
        )
    }

    pub fn with_operation_log_and_topology(
        path: impl Into<PathBuf>,
        local_node_id: u64,
        cluster_nodes: HashMap<u64, String>,
        auth_username: String,
        auth_password: String,
    ) -> Result<Self> {
        let operation_log = OperationLog::open(path)?;
        let rowstore = RowStore::new();
        let catalog = Catalog::new();
        let shard_map = shard_map_for_cluster(local_node_id, &cluster_nodes);
        let coordinator = Self {
            executor: SqlExecutor::new(catalog.clone(), rowstore.clone()),
            catalog,
            operation_log: Some(operation_log.clone()),
            rowstore,
            page_dir: None,
            distributed_txn_path: None,
            replica_log_path: None,
            state_lock: Arc::new(Mutex::new(())),
            shard_map,
            replica_groups: std::sync::Arc::new(Mutex::new(HashMap::new())),
            last_route: std::sync::Arc::new(RwLock::new(None)),
            local_node_id,
            cluster_nodes,
            auth_username,
            auth_password,
        };
        coordinator.recover()?;
        coordinator.recover_distributed_transactions()?;
        coordinator.reconcile_catalog_from_cluster()?;
        coordinator.load_or_rebuild_all_indexes()?;
        Ok(coordinator)
    }
}
