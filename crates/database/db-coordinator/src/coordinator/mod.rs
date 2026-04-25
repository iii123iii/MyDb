use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::future::Future;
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
use db_types::{ColumnSchema, ColumnType, ResultSet, Row, Value};
use db_wal::{CheckpointStats, DistributedTxnRole, DistributedTxnState, LogEntryId, OperationLog};

use crate::route::{DEFAULT_REPLICA_COUNT, DEFAULT_SHARD_COUNT};
use crate::route::{ExecutionRoute, ReplicationRoute};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MaintenanceStats {
    pub checkpoint: CheckpointStats,
    pub vacuum: db_rowstore::VacuumStats,
    pub indexes_rebuilt: usize,
    pub rows_indexed: usize,
}

pub const STORAGE_FORMAT_VERSION: u16 = 1;
pub const WAL_FORMAT_VERSION: u16 = 1;
pub const INDEX_FORMAT_VERSION: u16 = 1;
pub const BACKUP_FORMAT_VERSION: u16 = 1;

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

include!("constructors.rs");
include!("public_execution.rs");
include!("maintenance.rs");
include!("admin.rs");
include!("execution.rs");
include!("cluster.rs");
include!("distributed_txn_methods.rs");
include!("routing_replication.rs");
include!("defaults.rs");
include!("distributed_txn.rs");
include!("replication_log.rs");
include!("render.rs");
include!("merge.rs");
include!("codec.rs");

#[cfg(test)]
#[path = "../tests.rs"]
mod tests;
