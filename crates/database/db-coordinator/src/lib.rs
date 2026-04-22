mod route;

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use db_buffer::PAGE_SIZE;
use db_catalog::Catalog;
use db_client_core::ClientCore;
use db_common::{DbError, Result, next_identifier};
use db_planner::QueryPlanner;
use db_recovery::{recover_page_files, replayable_statements};
use db_replication::ReplicaGroup;
use db_rowstore::RowStore;
use db_sharding::ShardMap;
use db_sql_executor::IndexRebuildStats;
use db_sql_executor::SqlExecutor;
use db_sql_parser::{
    AggregateFunction, ComparisonOp, FilterExpr, Projection, SelectExpr, SelectSource, Statement,
    parse_sql,
};
use db_types::{ResultSet, Value};
use db_wal::{CheckpointStats, DistributedTxnRole, DistributedTxnState, LogEntryId, OperationLog};

use crate::route::{DEFAULT_REPLICA_COUNT, DEFAULT_SHARD_COUNT};

pub use crate::route::{ExecutionRoute, ReplicationRoute};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MaintenanceStats {
    pub checkpoint: CheckpointStats,
    pub vacuum: db_rowstore::VacuumStats,
    pub indexes_rebuilt: usize,
    pub rows_indexed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DistributedTxnRecord {
    role: DistributedTxnRole,
    distributed_id: [u8; 16],
    sql: String,
    statement_entry_id: Option<LogEntryId>,
    local_applied: bool,
    remote_nodes: Vec<u64>,
    remote_applied: Vec<u64>,
    completed: bool,
}

#[derive(Debug, Clone)]
pub struct DatabaseCoordinator {
    catalog: Catalog,
    executor: SqlExecutor,
    operation_log: Option<OperationLog>,
    rowstore: RowStore,
    page_dir: Option<PathBuf>,
    distributed_txn_path: Option<PathBuf>,
    replica_log_path: Option<PathBuf>,
    state_lock: Arc<Mutex<()>>,
    shard_map: ShardMap,
    replica_groups: std::sync::Arc<Mutex<HashMap<String, ReplicaGroup>>>,
    last_route: std::sync::Arc<RwLock<Option<ExecutionRoute>>>,
    local_node_id: u64,
    cluster_nodes: HashMap<u64, String>,
    auth_username: String,
    auth_password: String,
}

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
        let data_dir = data_dir.as_ref();
        let operation_log = OperationLog::open(data_dir.join("operations.log"))?;
        let catalog = Catalog::new_on_disk(data_dir.join("catalog.meta"))?;
        let page_dir = data_dir.join("tables");
        let distributed_txn_path = data_dir.join("distributed_txns.bin");
        let replica_log_path = data_dir.join("replication.log");
        let rowstore = RowStore::new_on_disk(&page_dir)?;
        let shard_map = shard_map_for_cluster(local_node_id, &cluster_nodes);
        let coordinator = Self {
            executor: SqlExecutor::new(catalog.clone(), rowstore.clone()),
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
        coordinator.rebuild_all_indexes()?;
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
        coordinator.rebuild_all_indexes()?;
        Ok(coordinator)
    }

    pub fn execute_sql(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_statement(statement, sql, true)
    }

    pub fn execute_sql_batch(&self, sql: &str) -> Result<Vec<ResultSet>> {
        let script = db_sql_parser::parse_sql_script(sql)?;
        let mut results = Vec::with_capacity(script.statements.len());
        for statement in script.statements {
            results.push(self.execute_statement(
                statement.statement,
                &statement.original_sql,
                true,
            )?);
        }
        Ok(results)
    }

    pub fn replay_sql(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_statement(statement, sql, false)
    }

    pub fn execute_local_sql(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_local_statement(statement, sql, true)
    }

    pub fn prepare_local_sql(&self, sql: &str) -> Result<()> {
        let statement = parse_sql(sql)?;
        self.validate_statement(&statement)
    }

    pub fn catalog_snapshot(&self) -> Result<Vec<u8>> {
        self.catalog.snapshot_bytes()
    }

    pub fn execute_local_sql_with_distributed_id(
        &self,
        sql: &str,
        distributed_txn_id: [u8; 16],
    ) -> Result<ResultSet> {
        let mut record = self
            .load_distributed_txn(distributed_txn_id)?
            .filter(|record| record.role == DistributedTxnRole::Participant)
            .unwrap_or_else(|| DistributedTxnRecord {
                role: DistributedTxnRole::Participant,
                distributed_id: distributed_txn_id,
                sql: sql.to_string(),
                statement_entry_id: None,
                local_applied: false,
                remote_nodes: Vec::new(),
                remote_applied: Vec::new(),
                completed: false,
            });
        if self.distributed_txn_is_applied(&record)? {
            if !record.local_applied || !record.completed {
                record.local_applied = true;
                record.completed = true;
                self.upsert_distributed_txn(&record)?;
            }
            return Ok(ResultSet::empty(0));
        }
        let statement = parse_sql(sql)?;
        let route = self.plan_route(&statement)?;
        let entry_id = next_identifier();
        record.sql = sql.to_string();
        record.statement_entry_id = Some(entry_id);
        record.local_applied = false;
        record.completed = false;
        self.upsert_distributed_txn(&record)?;
        let result = self.execute_local_statement_with_route_flags(
            statement,
            sql,
            true,
            route,
            false,
            Some(entry_id),
        )?;
        record.local_applied = true;
        record.completed = true;
        self.upsert_distributed_txn(&record)?;
        Ok(result)
    }

    pub fn apply_remote_replication(
        &self,
        table: &str,
        leader_id: u64,
        payload: Vec<u8>,
    ) -> Result<()> {
        self.append_replication_record(table, leader_id, &payload)?;
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        let _ = group.append_remote(payload);
        Ok(())
    }

    pub fn replica_log_len(&self, table: &str, leader_id: u64) -> Result<usize> {
        let key = replica_group_key(table, leader_id);
        let groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        Ok(groups.get(&key).map(|group| group.log_len()).unwrap_or(0))
    }

    pub fn last_execution_route(&self) -> Result<Option<ExecutionRoute>> {
        self.last_route
            .read()
            .map(|route| route.clone())
            .map_err(|_| DbError::invalid_state("execution route lock poisoned"))
    }

    pub fn rebuild_all_indexes(&self) -> Result<IndexRebuildStats> {
        self.executor.rebuild_all_indexes()
    }

    pub fn run_checkpoint_once(
        &self,
        min_wal_bytes: u64,
        max_wal_bytes: u64,
    ) -> Result<CheckpointStats> {
        let Some(operation_log) = &self.operation_log else {
            return Ok(CheckpointStats::default());
        };
        if !self.rowstore.path_is_persistent() {
            return Ok(CheckpointStats::default());
        }
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?;
        let wal_bytes = operation_log.len_bytes()?;
        if wal_bytes < min_wal_bytes {
            return Ok(CheckpointStats {
                checkpoint_lsn: operation_log.current_lsn()?,
                before_bytes: wal_bytes,
                after_bytes: wal_bytes,
                retained_distributed_states: 0,
            });
        }
        if wal_bytes > max_wal_bytes {
            return Ok(CheckpointStats {
                checkpoint_lsn: operation_log.current_lsn()?,
                before_bytes: wal_bytes,
                after_bytes: wal_bytes,
                retained_distributed_states: 0,
            });
        }
        operation_log.checkpoint()
    }

    pub fn run_vacuum_once(&self, min_dead_rows: usize) -> Result<MaintenanceStats> {
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?;
        let mut stats = MaintenanceStats::default();
        for table in self.catalog.table_names()? {
            let definition = self.catalog.get_table(&table)?;
            let vacuum = self.rowstore.vacuum_table(&definition, self.executor.transactions())?;
            if vacuum.removed_versions < min_dead_rows && vacuum.cleared_rolled_back_deletes == 0 {
                stats.vacuum.scanned_versions += vacuum.scanned_versions;
                stats.vacuum.removed_versions += vacuum.removed_versions;
                continue;
            }
            stats.vacuum.scanned_versions += vacuum.scanned_versions;
            stats.vacuum.removed_versions += vacuum.removed_versions;
            stats.vacuum.cleared_rolled_back_deletes += vacuum.cleared_rolled_back_deletes;
            let rebuild = self.executor.rebuild_all_indexes()?;
            stats.indexes_rebuilt += rebuild.indexes_rebuilt;
            stats.rows_indexed += rebuild.rows_indexed;
        }
        let _ = self.executor.transactions().compact_finished_states()?;
        Ok(stats)
    }

    pub fn run_maintenance_once(
        &self,
        min_wal_bytes: u64,
        max_wal_bytes: u64,
        min_dead_rows: usize,
    ) -> Result<MaintenanceStats> {
        let checkpoint = self.run_checkpoint_once(min_wal_bytes, max_wal_bytes)?;
        let mut stats = self.run_vacuum_once(min_dead_rows)?;
        stats.checkpoint = checkpoint;
        Ok(stats)
    }

    fn recover(&self) -> Result<()> {
        let Some(operation_log) = &self.operation_log else {
            return Ok(());
        };

        if self.rowstore.path_is_persistent() {
            if let Some(page_dir) = &self.page_dir {
                recover_page_files(operation_log, page_dir)?;
            }
            return Ok(());
        }

        for sql in replayable_statements(operation_log)? {
            self.replay_sql(&sql)?;
        }
        Ok(())
    }

    fn reconcile_catalog_from_cluster(&self) -> Result<()> {
        if !self.catalog.table_names()?.is_empty() || self.cluster_nodes.is_empty() {
            return Ok(());
        }

        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            let snapshot = match self.fetch_remote_catalog_snapshot(*node_id) {
                Ok(snapshot) if !snapshot.is_empty() => snapshot,
                Ok(_) => continue,
                Err(_) => continue,
            };
            let tables = self.catalog.load_snapshot_bytes(&snapshot)?;
            for table in &tables {
                self.rowstore.create_table(table)?;
            }
            return Ok(());
        }
        Ok(())
    }

    fn recover_distributed_transactions(&self) -> Result<()> {
        let pending = self
            .load_distributed_txns()?
            .into_iter()
            .filter(|record| record.role == DistributedTxnRole::Coordinator && !record.completed)
            .collect::<Vec<_>>();
        for record in pending {
            self.finish_distributed_txn(record)?;
        }
        Ok(())
    }

    fn finish_distributed_txn(&self, mut record: DistributedTxnRecord) -> Result<()> {
        if !self.distributed_txn_is_applied(&record)? {
            let statement = parse_sql(&record.sql)?;
            let route = self.plan_route(&statement)?;
            let entry_id = next_identifier();
            record.statement_entry_id = Some(entry_id);
            self.upsert_distributed_txn(&record)?;
            let _ = self.execute_local_statement_with_route_flags(
                statement,
                &record.sql,
                true,
                route,
                false,
                Some(entry_id),
            )?;
        }
        if !record.local_applied {
            record.local_applied = true;
            self.upsert_distributed_txn(&record)?;
        }

        for node_id in record.remote_nodes.clone() {
            if record.remote_applied.contains(&node_id) {
                continue;
            }
            let _ =
                self.execute_remote_sql_with_id(node_id, &record.sql, Some(record.distributed_id))?;
            record.remote_applied.push(node_id);
            self.upsert_distributed_txn(&record)?;
        }

        record.completed = true;
        self.upsert_distributed_txn(&record)
    }

    fn execute_statement(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        if let Statement::CreateTable { .. } | Statement::CreateIndex { .. } = &statement {
            return self.execute_create_table_clusterwide(statement, sql, persist);
        }
        if self.cluster_nodes.len() > 1
            && matches!(
                &statement,
                Statement::Select { source, .. } if matches!(source.as_ref(), SelectSource::InnerJoin { .. })
            )
        {
            return Err(DbError::query("distributed INNER JOIN execution is not supported yet"));
        }
        if let Some(fanout_result) = self.try_execute_fanout_read(&statement)? {
            return Ok(fanout_result);
        }
        if let Some(cluster_result) =
            self.try_execute_clusterwide_write(&statement, sql, persist)?
        {
            return Ok(cluster_result);
        }
        let route = self.plan_route(&statement)?;
        if let Some(target) = &route.target
            && target.node_id != self.local_node_id
        {
            let result = self.execute_remote_sql(target.node_id, sql)?;
            self.record_route(route)?;
            return Ok(result);
        }
        self.execute_local_statement_with_route(statement, sql, persist, route)
    }

    fn execute_local_statement(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        let route = self.plan_route(&statement)?;
        self.execute_local_statement_with_route_flags(statement, sql, persist, route, true, None)
    }

    fn execute_local_statement_with_route(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
        route: ExecutionRoute,
    ) -> Result<ResultSet> {
        self.execute_local_statement_with_route_flags(statement, sql, persist, route, true, None)
    }

    fn execute_local_statement_with_route_flags(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
        route: ExecutionRoute,
        replicate_remote_log: bool,
        entry_id_override: Option<LogEntryId>,
    ) -> Result<ResultSet> {
        let is_mutating = statement.is_mutating();
        let _maintenance_guard = if persist && is_mutating {
            Some(
                self.state_lock
                    .lock()
                    .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?,
            )
        } else {
            None
        };
        let mut pending_entry = None;
        let mut before_pages = None;
        if persist && is_mutating {
            self.ensure_replica_quorum(&route)?;
        }
        if persist
            && is_mutating
            && let Some(operation_log) = &self.operation_log
        {
            let entry_id = entry_id_override.unwrap_or_else(next_identifier);
            operation_log.begin_statement_with_id(entry_id, sql)?;
            if let Some(page_dir) = &self.page_dir {
                let snapshot = snapshot_page_directory(page_dir)?;
                append_before_images(operation_log, entry_id, &snapshot)?;
                before_pages = Some(snapshot);
            }
            pending_entry = Some(entry_id);
        }
        let plan = QueryPlanner::new(self.catalog.clone()).plan(statement)?;
        let result = self.executor.execute_plan(plan)?;
        self.record_route(route.clone())?;
        if persist && is_mutating && replicate_remote_log {
            self.record_replication(&route, sql)?;
        }
        if let Some(entry_id) = pending_entry
            && let Some(operation_log) = &self.operation_log
        {
            if let (Some(page_dir), Some(before_pages)) = (&self.page_dir, before_pages.as_ref()) {
                let after_pages = snapshot_page_directory(page_dir)?;
                append_changed_after_images(operation_log, entry_id, before_pages, &after_pages)?;
            }
            operation_log.commit_statement(entry_id)?;
        }
        Ok(result)
    }

    fn execute_create_table_clusterwide(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        self.execute_durable_clusterwide_sql(statement, sql, persist)
    }

    fn try_execute_fanout_read(&self, statement: &Statement) -> Result<Option<ResultSet>> {
        let Statement::Select { source, projection, filter, order_by, limit, offset } = statement
        else {
            return Ok(None);
        };
        if !matches!(source.as_ref(), SelectSource::Table(_)) {
            return Ok(None);
        }
        if self.cluster_nodes.is_empty() || primary_filter_value(filter.as_ref()).is_some() {
            return Ok(None);
        }
        if projection_has_aggregates(projection) {
            return Ok(Some(self.execute_fanout_aggregate_read(statement)?));
        }
        let unpaged_statement = select_without_pagination(statement)?;
        let unpaged_sql = render_select_without_pagination(statement)?;
        let local = self.execute_local_statement(unpaged_statement, &unpaged_sql, true)?;
        let mut remote_results = Vec::new();
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            remote_results.push(self.execute_remote_sql(*node_id, &unpaged_sql)?);
        }
        Ok(Some(merge_fanout_results(
            projection,
            order_by,
            *limit,
            *offset,
            local,
            remote_results,
        )?))
    }

    fn execute_fanout_aggregate_read(&self, statement: &Statement) -> Result<ResultSet> {
        let Statement::Select { source, projection, filter, .. } = statement else {
            return Err(DbError::query("fan-out aggregate execution requires a SELECT statement"));
        };
        let partial_sql = build_partial_aggregate_sql(source, projection, filter.as_ref())?;
        let local = self.execute_local_sql(&partial_sql)?;
        let mut remote_results = Vec::new();
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            remote_results.push(self.execute_remote_sql(*node_id, &partial_sql)?);
        }
        merge_partial_aggregate_results(projection, local, remote_results)
    }

    fn try_execute_clusterwide_write(
        &self,
        statement: &Statement,
        sql: &str,
        persist: bool,
    ) -> Result<Option<ResultSet>> {
        let should_broadcast = match statement {
            Statement::Update { filter, .. } | Statement::Delete { filter, .. } => {
                self.cluster_nodes.len() > 1 && primary_filter_value(filter.as_ref()).is_none()
            }
            _ => false,
        };
        if !should_broadcast {
            return Ok(None);
        }
        Ok(Some(self.execute_durable_clusterwide_sql(statement.clone(), sql, persist)?))
    }

    fn execute_durable_clusterwide_sql(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        let remote_nodes = self
            .cluster_nodes
            .keys()
            .copied()
            .filter(|node_id| *node_id != self.local_node_id)
            .collect::<Vec<_>>();

        self.prepare_clusterwide_sql(sql)?;
        let mut record = DistributedTxnRecord {
            role: DistributedTxnRole::Coordinator,
            distributed_id: next_identifier(),
            sql: sql.to_string(),
            statement_entry_id: None,
            local_applied: false,
            remote_nodes,
            remote_applied: Vec::new(),
            completed: false,
        };
        self.upsert_distributed_txn(&record)?;

        let route = self.plan_route(&statement)?;
        let entry_id = if persist && statement.is_mutating() && self.operation_log.is_some() {
            Some(next_identifier())
        } else {
            None
        };
        record.statement_entry_id = entry_id;
        self.upsert_distributed_txn(&record)?;
        let local = self.execute_local_statement_with_route_flags(
            statement, sql, persist, route, true, entry_id,
        )?;
        record.local_applied = true;
        self.upsert_distributed_txn(&record)?;

        let mut affected_rows = local.affected_rows;
        for node_id in record.remote_nodes.clone() {
            let remote =
                self.execute_remote_sql_with_id(node_id, sql, Some(record.distributed_id))?;
            affected_rows += remote.affected_rows;
            record.remote_applied.push(node_id);
            self.upsert_distributed_txn(&record)?;
        }

        record.completed = true;
        self.upsert_distributed_txn(&record)?;
        Ok(ResultSet::empty(affected_rows))
    }

    fn execute_remote_sql(&self, node_id: u64, sql: &str) -> Result<ResultSet> {
        self.execute_remote_sql_with_id(node_id, sql, None)
    }

    fn execute_remote_sql_with_id(
        &self,
        node_id: u64,
        sql: &str,
        distributed_txn_id: Option<[u8; 16]>,
    ) -> Result<ResultSet> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let sql = sql.to_string();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| {
                    DbError::invalid_state(format!("failed to build Tokio runtime: {error}"))
                })?;
            runtime.block_on(async {
                let mut client = ClientCore::connect(&addr, &username, &password).await?;
                client.execute_internal_sql_with_id(&sql, distributed_txn_id).await
            })
        })
        .join()
        .map_err(|_| DbError::invalid_state("remote execution thread panicked"))?
    }

    fn execute_remote_prepare_sql(&self, node_id: u64, sql: &str) -> Result<()> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let sql = sql.to_string();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| {
                    DbError::invalid_state(format!("failed to build Tokio runtime: {error}"))
                })?;
            runtime.block_on(async {
                let mut client = ClientCore::connect(&addr, &username, &password).await?;
                client.prepare_internal_sql(&sql).await
            })
        })
        .join()
        .map_err(|_| DbError::invalid_state("remote prepare thread panicked"))?
    }

    fn fetch_remote_catalog_snapshot(&self, node_id: u64) -> Result<Vec<u8>> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| {
                    DbError::invalid_state(format!("failed to build Tokio runtime: {error}"))
                })?;
            runtime.block_on(async {
                let mut client = ClientCore::connect(&addr, &username, &password).await?;
                client.fetch_catalog_snapshot().await
            })
        })
        .join()
        .map_err(|_| DbError::invalid_state("remote catalog thread panicked"))?
    }

    fn execute_remote_replicate_log(
        &self,
        node_id: u64,
        table: &str,
        leader_id: u64,
        payload: Vec<u8>,
    ) -> Result<()> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let table = table.to_string();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| {
                    DbError::invalid_state(format!("failed to build Tokio runtime: {error}"))
                })?;
            runtime.block_on(async {
                let mut client = ClientCore::connect(&addr, &username, &password).await?;
                client.replicate_log(&table, leader_id, payload).await
            })
        })
        .join()
        .map_err(|_| DbError::invalid_state("remote replicate thread panicked"))?
    }

    fn prepare_clusterwide_sql(&self, sql: &str) -> Result<()> {
        self.prepare_local_sql(sql)?;
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            self.execute_remote_prepare_sql(*node_id, sql)?;
        }
        Ok(())
    }

    fn load_distributed_txns(&self) -> Result<Vec<DistributedTxnRecord>> {
        if let Some(operation_log) = &self.operation_log {
            return Ok(operation_log
                .load_distributed_txn_states()?
                .into_iter()
                .map(DistributedTxnRecord::from_wal_state)
                .collect());
        }
        let Some(path) = &self.distributed_txn_path else {
            return Ok(Vec::new());
        };
        if !path.exists() {
            return Ok(Vec::new());
        }
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("distributed transaction state lock poisoned"))?;
        decode_distributed_txns(&fs::read(path)?)
    }

    fn upsert_distributed_txn(&self, record: &DistributedTxnRecord) -> Result<()> {
        if let Some(operation_log) = &self.operation_log {
            return operation_log.append_distributed_txn_state(&record.to_wal_state());
        }
        let Some(path) = &self.distributed_txn_path else {
            return Ok(());
        };
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("distributed transaction state lock poisoned"))?;
        let mut records =
            if path.exists() { decode_distributed_txns(&fs::read(path)?)? } else { Vec::new() };
        if let Some(existing) =
            records.iter_mut().find(|existing| existing.distributed_id == record.distributed_id)
        {
            *existing = record.clone();
        } else {
            records.push(record.clone());
        }
        fs::write(path, encode_distributed_txns(&records)?)?;
        Ok(())
    }

    fn load_distributed_txn(&self, txn_id: [u8; 16]) -> Result<Option<DistributedTxnRecord>> {
        Ok(self.load_distributed_txns()?.into_iter().find(|record| record.distributed_id == txn_id))
    }

    fn distributed_txn_is_applied(&self, record: &DistributedTxnRecord) -> Result<bool> {
        if record.local_applied {
            return Ok(true);
        }
        let Some(operation_log) = &self.operation_log else {
            return Ok(false);
        };
        match record.statement_entry_id {
            Some(entry_id) => operation_log.has_committed_entry(entry_id),
            None => Ok(false),
        }
    }

    fn validate_statement(&self, statement: &Statement) -> Result<()> {
        match statement {
            Statement::CreateTable { name, .. } => {
                if self.catalog.get_table(name).is_ok() {
                    return Err(DbError::invalid_input(format!("table '{name}' already exists")));
                }
                Ok(())
            }
            Statement::CreateIndex { name, table, column } => {
                let definition = self.catalog.get_table(table)?;
                if self.catalog.get_index(name).is_ok() {
                    return Err(DbError::invalid_input(format!("index '{name}' already exists")));
                }
                if !definition
                    .columns
                    .iter()
                    .any(|candidate| candidate.name.eq_ignore_ascii_case(column))
                {
                    return Err(DbError::invalid_input(format!(
                        "unknown index column '{table}.{column}'"
                    )));
                }
                Ok(())
            }
            Statement::Insert { table, .. }
            | Statement::InsertRows { table, .. }
            | Statement::Update { table, .. }
            | Statement::Delete { table, .. } => {
                let _ = self.catalog.get_table(table)?;
                Ok(())
            }
            Statement::Select { source, .. } => match source.as_ref() {
                SelectSource::Table(table) => {
                    let _ = self.catalog.get_table(&table.name)?;
                    Ok(())
                }
                SelectSource::InnerJoin { left, right, .. } => {
                    let _ = self.catalog.get_table(&left.name)?;
                    let _ = self.catalog.get_table(&right.name)?;
                    Ok(())
                }
            },
        }
    }

    fn plan_route(&self, statement: &Statement) -> Result<ExecutionRoute> {
        let table = statement_table(statement).map(str::to_string);
        let target = table.as_ref().map(|table| {
            let routing_key = routing_key(table, statement);
            self.shard_map.assign(&routing_key)
        });
        let replication = match (&table, &target, statement.is_mutating()) {
            (Some(table), Some(target), true) => {
                Some(self.replication_route(table, target.node_id)?)
            }
            _ => None,
        };
        Ok(ExecutionRoute { table, target, replication })
    }

    fn replication_route(&self, table: &str, leader_id: u64) -> Result<ReplicationRoute> {
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        Ok(ReplicationRoute {
            leader_id: group.leader_id(),
            healthy_replicas: group.healthy_replica_count(),
            quorum_size: group.quorum_size(),
            replica_count: group.replicas().len(),
        })
    }

    fn ensure_replica_quorum(&self, route: &ExecutionRoute) -> Result<()> {
        let (Some(table), Some(replication)) = (route.table.as_deref(), route.replication.as_ref())
        else {
            return Ok(());
        };
        let key = replica_group_key(table, replication.leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(replication.leader_id, DEFAULT_REPLICA_COUNT));
        group.ensure_quorum()
    }

    fn record_replication(&self, route: &ExecutionRoute, sql: &str) -> Result<()> {
        let (Some(table), Some(replication)) = (route.table.as_deref(), route.replication.as_ref())
        else {
            return Ok(());
        };
        self.append_replication_log(table, replication.leader_id, sql.as_bytes().to_vec())?;
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id || *node_id == replication.leader_id {
                continue;
            }
            self.execute_remote_replicate_log(
                *node_id,
                table,
                replication.leader_id,
                sql.as_bytes().to_vec(),
            )?;
        }
        Ok(())
    }

    fn append_replication_log(&self, table: &str, leader_id: u64, payload: Vec<u8>) -> Result<()> {
        self.append_replication_record(table, leader_id, &payload)?;
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        let _ = group.append(payload)?;
        Ok(())
    }

    fn append_replication_record(&self, table: &str, leader_id: u64, payload: &[u8]) -> Result<()> {
        let Some(path) = &self.replica_log_path else {
            return Ok(());
        };
        let mut out = Vec::new();
        write_string(&mut out, table)?;
        out.extend_from_slice(&leader_id.to_be_bytes());
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .map_err(|_| DbError::invalid_input("replication payload too large"))?
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(
            &u32::try_from(out.len())
                .map_err(|_| DbError::invalid_input("replication record too large"))?
                .to_be_bytes(),
        )?;
        file.write_all(&out)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }

    fn restore_replica_groups(&self) -> Result<()> {
        let Some(path) = &self.replica_log_path else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let bytes = fs::read(path)?;
        for record in decode_replication_records(&bytes)? {
            let key = replica_group_key(&record.table, record.leader_id);
            let mut groups = self
                .replica_groups
                .lock()
                .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
            let group = groups
                .entry(key)
                .or_insert_with(|| ReplicaGroup::new(record.leader_id, DEFAULT_REPLICA_COUNT));
            let _ = group.append_remote(record.payload);
        }
        Ok(())
    }

    fn record_route(&self, route: ExecutionRoute) -> Result<()> {
        let mut last_route = self
            .last_route
            .write()
            .map_err(|_| DbError::invalid_state("execution route lock poisoned"))?;
        *last_route = Some(route);
        Ok(())
    }
}

impl Default for DatabaseCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl DistributedTxnRecord {
    fn to_wal_state(&self) -> DistributedTxnState {
        DistributedTxnState {
            distributed_id: self.distributed_id,
            role: self.role,
            sql: self.sql.clone(),
            statement_entry_id: self.statement_entry_id,
            local_applied: self.local_applied,
            remote_nodes: self.remote_nodes.clone(),
            remote_applied: self.remote_applied.clone(),
            completed: self.completed,
        }
    }

    fn from_wal_state(state: DistributedTxnState) -> Self {
        Self {
            role: state.role,
            distributed_id: state.distributed_id,
            sql: state.sql,
            statement_entry_id: state.statement_entry_id,
            local_applied: state.local_applied,
            remote_nodes: state.remote_nodes,
            remote_applied: state.remote_applied,
            completed: state.completed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplicationLogRecord {
    table: String,
    leader_id: u64,
    payload: Vec<u8>,
}

type PageDirectorySnapshot = HashMap<String, Vec<Vec<u8>>>;

fn snapshot_page_directory(page_dir: &Path) -> Result<PageDirectorySnapshot> {
    let mut snapshot = HashMap::new();
    if !page_dir.exists() {
        return Ok(snapshot);
    }

    for entry in fs::read_dir(page_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("pages") {
            continue;
        }

        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| DbError::protocol("table page file name is invalid UTF-8"))?
            .to_string();
        let bytes = fs::read(&path)?;
        if bytes.len() % PAGE_SIZE != 0 {
            return Err(DbError::protocol("page file has a non-page-aligned tail"));
        }
        let pages = bytes.chunks(PAGE_SIZE).map(|page| page.to_vec()).collect();
        snapshot.insert(file_name, pages);
    }

    Ok(snapshot)
}

fn append_before_images(
    log: &OperationLog,
    entry_id: LogEntryId,
    snapshot: &PageDirectorySnapshot,
) -> Result<()> {
    let mut files = snapshot.keys().cloned().collect::<Vec<_>>();
    files.sort();
    for file_name in files {
        let pages = &snapshot[&file_name];
        for (page_id, page) in pages.iter().enumerate() {
            log.append_page_before_image(entry_id, &file_name, page_id as u64, Some(page))?;
        }
    }
    Ok(())
}

fn append_changed_after_images(
    log: &OperationLog,
    entry_id: LogEntryId,
    before: &PageDirectorySnapshot,
    after: &PageDirectorySnapshot,
) -> Result<()> {
    let mut files = BTreeSet::new();
    files.extend(before.keys().cloned());
    files.extend(after.keys().cloned());

    for file_name in files {
        let before_pages = before.get(&file_name).map(Vec::as_slice).unwrap_or(&[]);
        let after_pages = after.get(&file_name).map(Vec::as_slice).unwrap_or(&[]);
        let page_count = before_pages.len().max(after_pages.len());
        for page_id in 0..page_count {
            let before_page = before_pages.get(page_id);
            let after_page = after_pages.get(page_id);
            if before_page == after_page {
                continue;
            }
            log.append_page_after_image(
                entry_id,
                &file_name,
                page_id as u64,
                after_page.map(Vec::as_slice),
            )?;
        }
    }

    Ok(())
}

fn shard_map_for_cluster(local_node_id: u64, cluster_nodes: &HashMap<u64, String>) -> ShardMap {
    if cluster_nodes.is_empty() {
        return ShardMap::new(DEFAULT_SHARD_COUNT, vec![local_node_id]);
    }
    let mut nodes = cluster_nodes.keys().copied().collect::<Vec<_>>();
    nodes.sort_unstable();
    ShardMap::new(DEFAULT_SHARD_COUNT, nodes)
}

fn statement_table(statement: &Statement) -> Option<&str> {
    match statement {
        Statement::CreateTable { name, .. } => Some(name),
        Statement::CreateIndex { table, .. } => Some(table),
        Statement::Insert { table, .. }
        | Statement::InsertRows { table, .. }
        | Statement::Update { table, .. }
        | Statement::Delete { table, .. } => Some(table),
        Statement::Select { source, .. } => match source.as_ref() {
            SelectSource::Table(table) => Some(&table.name),
            SelectSource::InnerJoin { .. } => None,
        },
    }
}

fn routing_key(table: &str, statement: &Statement) -> String {
    let suffix = match statement {
        Statement::Insert { values, .. } => values.first().map(render_value_for_routing),
        Statement::InsertRows { rows, .. } => {
            rows.first().and_then(|values| values.first()).map(render_value_for_routing)
        }
        Statement::Select { filter, .. }
        | Statement::Update { filter, .. }
        | Statement::Delete { filter, .. } => {
            primary_filter_value(filter.as_ref()).map(render_value_for_routing)
        }
        Statement::CreateTable { .. } | Statement::CreateIndex { .. } => None,
    }
    .unwrap_or_else(|| table.to_string());
    format!("{table}:{suffix}")
}

fn replica_group_key(table: &str, leader_id: u64) -> String {
    format!("{table}@leader:{leader_id}")
}

fn primary_filter_value(filter: Option<&FilterExpr>) -> Option<&Value> {
    let filter = filter?;
    match filter {
        FilterExpr::Comparison { column, op: ComparisonOp::Eq, value }
            if column.column.eq_ignore_ascii_case("id") =>
        {
            Some(value)
        }
        FilterExpr::And(left, right) => {
            primary_filter_value(Some(left)).or_else(|| primary_filter_value(Some(right)))
        }
        _ => None,
    }
}

fn select_without_pagination(statement: &Statement) -> Result<Statement> {
    let Statement::Select { source, projection, filter, order_by, .. } = statement else {
        return Err(DbError::query("expected SELECT statement"));
    };
    Ok(Statement::Select {
        source: source.clone(),
        projection: projection.clone(),
        filter: filter.clone(),
        order_by: order_by.clone(),
        limit: None,
        offset: None,
    })
}

fn render_select_without_pagination(statement: &Statement) -> Result<String> {
    let Statement::Select { source, projection, filter, order_by, .. } = statement else {
        return Err(DbError::query("expected SELECT statement"));
    };
    let mut sql =
        format!("SELECT {} FROM {}", render_projection(projection)?, render_select_source(source));
    if let Some(filter) = filter {
        sql.push_str(" WHERE ");
        sql.push_str(&render_filter_expr(filter));
    }
    if !order_by.is_empty() {
        sql.push_str(" ORDER BY ");
        sql.push_str(&order_by.iter().map(render_order_by_expr).collect::<Vec<_>>().join(", "));
    }
    sql.push(';');
    Ok(sql)
}

fn render_projection(projection: &Projection) -> Result<String> {
    match projection {
        Projection::Wildcard => Ok("*".to_string()),
        Projection::Expressions(expressions) => expressions
            .iter()
            .map(render_select_expr)
            .collect::<Result<Vec<_>>>()
            .map(|parts| parts.join(", ")),
    }
}

fn render_select_expr(expression: &SelectExpr) -> Result<String> {
    Ok(match expression {
        SelectExpr::Column { column, alias } => render_alias(render_column_ref(column), alias),
        SelectExpr::Aggregate(aggregate) => {
            let function = match aggregate.function {
                AggregateFunction::Count => "COUNT",
                AggregateFunction::Sum => "SUM",
                AggregateFunction::Avg => "AVG",
                AggregateFunction::Min => "MIN",
                AggregateFunction::Max => "MAX",
            };
            let argument =
                aggregate.column.as_ref().map(render_column_ref).unwrap_or_else(|| "*".to_string());
            render_alias(format!("{function}({argument})"), &aggregate.alias)
        }
    })
}

fn render_alias(expression: String, alias: &Option<String>) -> String {
    match alias {
        Some(alias) => format!("{expression} AS {alias}"),
        None => expression,
    }
}

fn render_order_by_expr(expr: &db_sql_parser::OrderByExpr) -> String {
    let mut out = render_column_ref(&expr.column);
    if !expr.asc {
        out.push_str(" DESC");
    }
    if let Some(nulls_first) = expr.nulls_first {
        out.push_str(if nulls_first { " NULLS FIRST" } else { " NULLS LAST" });
    }
    out
}

fn render_value_for_routing(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::SmallInt(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Double(value) => value.to_string(),
        Value::Numeric(value)
        | Value::Date(value)
        | Value::Timestamp(value)
        | Value::Json(value)
        | Value::Uuid(value) => value.clone(),
        Value::Binary(value) => format!("{value:?}"),
        Value::Boolean(value) => value.to_string(),
        Value::Text(value) => value.clone(),
    }
}

fn merge_fanout_results(
    projection: &Projection,
    order_by: &[db_sql_parser::OrderByExpr],
    limit: Option<usize>,
    offset: Option<usize>,
    local: ResultSet,
    remotes: Vec<ResultSet>,
) -> Result<ResultSet> {
    let mut all_results = Vec::with_capacity(remotes.len() + 1);
    all_results.push(local);
    all_results.extend(remotes);

    if projection_has_aggregates(projection) {
        return merge_aggregate_results(projection, all_results);
    }

    let columns = all_results.first().map(|result| result.columns.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    for result in all_results {
        rows.extend(result.rows);
    }
    if !order_by.is_empty() {
        sort_rows(&columns, &mut rows, order_by)?;
    }
    apply_offset_limit(&mut rows, offset, limit);
    Ok(ResultSet { columns, rows, affected_rows: 0 })
}

fn build_partial_aggregate_sql(
    source: &SelectSource,
    projection: &Projection,
    filter: Option<&FilterExpr>,
) -> Result<String> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query("aggregate fan-out requires explicit projection"));
    };
    let mut parts = Vec::new();
    for (index, expression) in expressions.iter().enumerate() {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        match aggregate.function {
            AggregateFunction::Avg => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("AVG requires a column"))?;
                let column_sql = render_column_ref(column);
                parts.push(format!("COUNT({column_sql}) AS __avg_count_{index}"));
                parts.push(format!("SUM({column_sql}) AS __avg_sum_{index}"));
            }
            AggregateFunction::Count => {
                let expr = aggregate
                    .column
                    .as_ref()
                    .map(render_column_ref)
                    .unwrap_or_else(|| "*".to_string());
                parts.push(format!("COUNT({expr}) AS __agg_{index}"));
            }
            AggregateFunction::Sum => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("SUM requires a column"))?;
                parts.push(format!("SUM({}) AS __agg_{index}", render_column_ref(column)));
            }
            AggregateFunction::Min => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("MIN requires a column"))?;
                parts.push(format!("MIN({}) AS __agg_{index}", render_column_ref(column)));
            }
            AggregateFunction::Max => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("MAX requires a column"))?;
                parts.push(format!("MAX({}) AS __agg_{index}", render_column_ref(column)));
            }
        }
    }

    let mut sql = format!("SELECT {} FROM {}", parts.join(", "), render_select_source(source));
    if let Some(filter) = filter {
        sql.push_str(" WHERE ");
        sql.push_str(&render_filter_expr(filter));
    }
    sql.push(';');
    Ok(sql)
}

fn render_select_source(source: &SelectSource) -> String {
    match source {
        SelectSource::Table(table) => render_table_ref(table),
        SelectSource::InnerJoin { left, right, on } => format!(
            "{} INNER JOIN {} ON {} = {}",
            render_table_ref(left),
            render_table_ref(right),
            render_column_ref(&on.left),
            render_column_ref(&on.right)
        ),
    }
}

fn render_table_ref(table: &db_sql_parser::TableRef) -> String {
    match &table.alias {
        Some(alias) => format!("{} AS {alias}", table.name),
        None => table.name.clone(),
    }
}

fn render_column_ref(column: &db_sql_parser::ColumnRef) -> String {
    match &column.table {
        Some(table) => format!("{table}.{}", column.column),
        None => column.column.clone(),
    }
}

fn render_filter_expr(filter: &FilterExpr) -> String {
    match filter {
        FilterExpr::Comparison { column, op, value } => {
            format!(
                "{} {} {}",
                render_column_ref(column),
                render_comparison_op(*op),
                render_literal(value)
            )
        }
        FilterExpr::And(left, right) => {
            format!("({} AND {})", render_filter_expr(left), render_filter_expr(right))
        }
        FilterExpr::Or(left, right) => {
            format!("({} OR {})", render_filter_expr(left), render_filter_expr(right))
        }
    }
}

fn render_comparison_op(op: ComparisonOp) -> &'static str {
    match op {
        ComparisonOp::Eq => "=",
        ComparisonOp::NotEq => "!=",
        ComparisonOp::Gt => ">",
        ComparisonOp::Gte => ">=",
        ComparisonOp::Lt => "<",
        ComparisonOp::Lte => "<=",
    }
}

fn render_literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::SmallInt(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Double(value) => value.to_string(),
        Value::Numeric(value) => value.clone(),
        Value::Date(value) | Value::Timestamp(value) | Value::Json(value) | Value::Uuid(value) => {
            format!("'{}'", value.replace('\'', "''"))
        }
        Value::Binary(value) => format!("'{value:?}'"),
        Value::Boolean(value) => value.to_string(),
        Value::Text(value) => format!("'{}'", value.replace('\'', "''")),
    }
}

fn merge_aggregate_results(projection: &Projection, results: Vec<ResultSet>) -> Result<ResultSet> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query(
            "distributed aggregate fan-out requires explicit aggregate expressions",
        ));
    };
    if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(aggregate) if aggregate.function == AggregateFunction::Avg)) {
        return Err(DbError::query("distributed AVG fan-out is not supported yet"));
    }
    let columns = results.first().map(|result| result.columns.clone()).unwrap_or_default();
    let mut merged = Vec::with_capacity(expressions.len());
    for (index, expression) in expressions.iter().enumerate() {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        let values = results
            .iter()
            .filter_map(|result| result.rows.first())
            .filter_map(|row| row.values.get(index))
            .cloned()
            .collect::<Vec<_>>();
        merged.push(merge_aggregate_value(aggregate.function, &values)?);
    }
    Ok(ResultSet { columns, rows: vec![db_types::Row { values: merged }], affected_rows: 0 })
}

fn merge_partial_aggregate_results(
    projection: &Projection,
    local: ResultSet,
    remotes: Vec<ResultSet>,
) -> Result<ResultSet> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query("aggregate fan-out requires explicit projection"));
    };
    let mut shards = Vec::with_capacity(remotes.len() + 1);
    shards.push(local);
    shards.extend(remotes);
    let mut values = Vec::with_capacity(expressions.len());
    let mut partial_index = 0;
    for expression in expressions {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        match aggregate.function {
            AggregateFunction::Avg => {
                let mut total_count = 0_i64;
                let mut total_sum = 0_i64;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        total_count +=
                            numeric_value(row.values.get(partial_index).unwrap_or(&Value::Null))?;
                        total_sum += numeric_value(
                            row.values.get(partial_index + 1).unwrap_or(&Value::Null),
                        )?;
                    }
                }
                values.push(if total_count == 0 {
                    Value::Null
                } else {
                    Value::BigInt(total_sum / total_count)
                });
                partial_index += 2;
            }
            AggregateFunction::Count | AggregateFunction::Sum => {
                let mut total = 0_i64;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        total +=
                            numeric_value(row.values.get(partial_index).unwrap_or(&Value::Null))?;
                    }
                }
                values.push(Value::BigInt(total));
                partial_index += 1;
            }
            AggregateFunction::Min => {
                let mut min_value = None;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        let value = row.values.get(partial_index).cloned().unwrap_or(Value::Null);
                        if matches!(value, Value::Null) {
                            continue;
                        }
                        min_value = Some(match min_value {
                            Some(current) if compare_result_values(&current, &value).is_lt() => {
                                current
                            }
                            _ => value,
                        });
                    }
                }
                values.push(min_value.unwrap_or(Value::Null));
                partial_index += 1;
            }
            AggregateFunction::Max => {
                let mut max_value = None;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        let value = row.values.get(partial_index).cloned().unwrap_or(Value::Null);
                        if matches!(value, Value::Null) {
                            continue;
                        }
                        max_value = Some(match max_value {
                            Some(current) if compare_result_values(&current, &value).is_gt() => {
                                current
                            }
                            _ => value,
                        });
                    }
                }
                values.push(max_value.unwrap_or(Value::Null));
                partial_index += 1;
            }
        }
    }

    let columns = expressions
        .iter()
        .enumerate()
        .map(|(index, expression)| match expression {
            SelectExpr::Aggregate(aggregate) => db_types::ColumnSchema {
                name: aggregate.alias.clone().unwrap_or_else(|| format!("agg_{index}")),
                column_type: db_types::ColumnType::BigInt,
                nullable: true,
            },
            SelectExpr::Column { .. } => unreachable!(),
        })
        .collect();
    Ok(ResultSet { columns, rows: vec![db_types::Row { values }], affected_rows: 0 })
}

fn numeric_value(value: &Value) -> Result<i64> {
    match value {
        Value::Integer(value) => Ok(i64::from(*value)),
        Value::BigInt(value) => Ok(*value),
        Value::Null => Ok(0),
        _ => Err(DbError::query("aggregate shard result had unexpected type")),
    }
}

fn merge_aggregate_value(function: AggregateFunction, values: &[Value]) -> Result<Value> {
    Ok(match function {
        AggregateFunction::Count | AggregateFunction::Sum => Value::BigInt(
            values
                .iter()
                .map(|value| {
                    Ok(match value {
                        Value::Integer(value) => i64::from(*value),
                        Value::BigInt(value) => *value,
                        Value::Null => 0,
                        _ => {
                            return Err(DbError::query(
                                "aggregate shard result had unexpected type",
                            ));
                        }
                    })
                })
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .sum(),
        ),
        AggregateFunction::Min => {
            values.iter().cloned().min_by(compare_result_values).unwrap_or(Value::Null)
        }
        AggregateFunction::Max => {
            values.iter().cloned().max_by(compare_result_values).unwrap_or(Value::Null)
        }
        AggregateFunction::Avg => {
            return Err(DbError::query("distributed AVG fan-out is not supported yet"));
        }
    })
}

fn compare_result_values(left: &Value, right: &Value) -> std::cmp::Ordering {
    match (left, right) {
        (Value::Integer(left), Value::Integer(right)) => left.cmp(right),
        (Value::Integer(left), Value::BigInt(right)) => i64::from(*left).cmp(right),
        (Value::BigInt(left), Value::Integer(right)) => left.cmp(&i64::from(*right)),
        (Value::BigInt(left), Value::BigInt(right)) => left.cmp(right),
        (Value::Text(left), Value::Text(right)) => left.cmp(right),
        (Value::Boolean(left), Value::Boolean(right)) => left.cmp(right),
        (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
        (Value::Null, _) => std::cmp::Ordering::Greater,
        (_, Value::Null) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    }
}

fn sort_rows(
    columns: &[db_types::ColumnSchema],
    rows: &mut [db_types::Row],
    order_by: &[db_sql_parser::OrderByExpr],
) -> Result<()> {
    let indices = order_by
        .iter()
        .map(|expr| {
            columns
                .iter()
                .position(|column| {
                    column.name.eq_ignore_ascii_case(&expr.column.column)
                        || column.name.eq_ignore_ascii_case(&format!(
                            "{}.{}",
                            expr.column.table.clone().unwrap_or_default(),
                            expr.column.column
                        ))
                })
                .ok_or_else(|| {
                    DbError::query(format!(
                        "ORDER BY column '{}' not present in result set",
                        expr.column.column
                    ))
                })
        })
        .collect::<Result<Vec<_>>>()?;

    rows.sort_by(|left, right| {
        for (expr, index) in order_by.iter().zip(indices.iter()) {
            let ordering = compare_result_values(&left.values[*index], &right.values[*index]);
            if ordering != std::cmp::Ordering::Equal {
                return if expr.asc { ordering } else { ordering.reverse() };
            }
        }
        std::cmp::Ordering::Equal
    });
    Ok(())
}

fn apply_offset_limit(rows: &mut Vec<db_types::Row>, offset: Option<usize>, limit: Option<usize>) {
    if let Some(offset) = offset {
        if offset >= rows.len() {
            rows.clear();
            return;
        }
        rows.drain(0..offset);
    }
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
}

fn projection_has_aggregates(projection: &Projection) -> bool {
    matches!(projection, Projection::Expressions(expressions) if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(_))))
}

fn encode_distributed_txns(records: &[DistributedTxnRecord]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&(records.len() as u32).to_be_bytes());
    for record in records {
        out.extend_from_slice(&record.distributed_id);
        out.push(match record.role {
            DistributedTxnRole::Coordinator => 1,
            DistributedTxnRole::Participant => 2,
        });
        write_string(&mut out, &record.sql)?;
        match record.statement_entry_id {
            Some(entry_id) => {
                out.push(1);
                out.extend_from_slice(&entry_id);
            }
            None => out.push(0),
        }
        out.push(u8::from(record.local_applied));
        out.extend_from_slice(&(record.remote_nodes.len() as u32).to_be_bytes());
        for node_id in &record.remote_nodes {
            out.extend_from_slice(&node_id.to_be_bytes());
        }
        out.extend_from_slice(&(record.remote_applied.len() as u32).to_be_bytes());
        for node_id in &record.remote_applied {
            out.extend_from_slice(&node_id.to_be_bytes());
        }
        out.push(u8::from(record.completed));
    }
    Ok(out)
}

fn decode_distributed_txns(bytes: &[u8]) -> Result<Vec<DistributedTxnRecord>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut offset = 0;
    let count = read_u32(bytes, &mut offset)? as usize;
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        let distributed_id = read_id(bytes, &mut offset)?;
        let role = match read_u8(bytes, &mut offset)? {
            1 => DistributedTxnRole::Coordinator,
            2 => DistributedTxnRole::Participant,
            _ => return Err(DbError::protocol("distributed state role is invalid")),
        };
        let sql = read_string(bytes, &mut offset)?;
        let statement_entry_id = match read_u8(bytes, &mut offset)? {
            0 => None,
            1 => Some(read_id(bytes, &mut offset)?),
            _ => return Err(DbError::protocol("distributed state statement id flag is invalid")),
        };
        let local_applied = read_u8(bytes, &mut offset)? != 0;
        let remote_nodes = read_u64_list(bytes, &mut offset)?;
        let remote_applied = read_u64_list(bytes, &mut offset)?;
        let completed = read_u8(bytes, &mut offset)? != 0;
        records.push(DistributedTxnRecord {
            role,
            distributed_id,
            sql,
            statement_entry_id,
            local_applied,
            remote_nodes,
            remote_applied,
            completed,
        });
    }
    Ok(records)
}

fn decode_replication_records(bytes: &[u8]) -> Result<Vec<ReplicationLogRecord>> {
    let mut records = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        if bytes.len() - offset < 4 {
            break;
        }
        let len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        offset += 4;
        if bytes.len() - offset < len {
            break;
        }
        let record_bytes = &bytes[offset..offset + len];
        offset += len;

        let mut record_offset = 0;
        let table = read_string(record_bytes, &mut record_offset)?;
        let leader_id = read_u64(record_bytes, &mut record_offset)?;
        let payload_len = read_u32(record_bytes, &mut record_offset)? as usize;
        let payload = read_slice(record_bytes, &mut record_offset, payload_len)?.to_vec();
        records.push(ReplicationLogRecord { table, leader_id, payload });
    }
    Ok(records)
}

fn write_string(out: &mut Vec<u8>, value: &str) -> Result<()> {
    let bytes = value.as_bytes();
    out.extend_from_slice(
        &u32::try_from(bytes.len())
            .map_err(|_| DbError::invalid_input("distributed state string too large"))?
            .to_be_bytes(),
    );
    out.extend_from_slice(bytes);
    Ok(())
}

fn read_slice<'a>(bytes: &'a [u8], offset: &mut usize, len: usize) -> Result<&'a [u8]> {
    let end = (*offset)
        .checked_add(len)
        .ok_or_else(|| DbError::protocol("distributed state offset overflow"))?;
    if end > bytes.len() {
        return Err(DbError::protocol("distributed state ended unexpectedly"));
    }
    let slice = &bytes[*offset..end];
    *offset = end;
    Ok(slice)
}

fn read_u8(bytes: &[u8], offset: &mut usize) -> Result<u8> {
    Ok(read_slice(bytes, offset, 1)?[0])
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32> {
    let slice = read_slice(bytes, offset, 4)?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let slice = read_slice(bytes, offset, 8)?;
    Ok(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_id(bytes: &[u8], offset: &mut usize) -> Result<[u8; 16]> {
    let slice = read_slice(bytes, offset, 16)?;
    let mut id = [0_u8; 16];
    id.copy_from_slice(slice);
    Ok(id)
}

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String> {
    let len = read_u32(bytes, offset)? as usize;
    let slice = read_slice(bytes, offset, len)?;
    String::from_utf8(slice.to_vec())
        .map_err(|_| DbError::protocol("distributed state contains invalid UTF-8"))
}

fn read_u64_list(bytes: &[u8], offset: &mut usize) -> Result<Vec<u64>> {
    let count = read_u32(bytes, offset)? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(read_u64(bytes, offset)?);
    }
    Ok(values)
}

#[cfg(test)]
mod tests;
