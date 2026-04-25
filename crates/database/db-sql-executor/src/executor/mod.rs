use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use db_catalog::{
    Catalog, IndexDefinition, IndexKind, IndexPrefixStats, IndexStats, TableDefinition, TableStats,
};
use db_common::{DbError, Result};
use db_index::{BTreeIndex, INDEX_SNAPSHOT_FORMAT_VERSION, IndexKey, IndexRangeBound};
use db_planner::{
    PhysicalPlan, PlannedSource, PlannedTable, QueryPlanner, RangeBound, TableAccess,
    source_estimate,
};
use db_rowstore::RowStore;
use db_sql_parser::{ColumnRef, FilterExpr, OrderByExpr, Projection, Statement, TableRef};
use db_txn::{Transaction, TransactionManager};
use db_types::{ColumnSchema, ColumnType, ResultSet, Row, Value};
use sqlparser::ast::{
    BinaryOperator as AstBinaryOperator, Expr as AstExpr, FunctionArg, FunctionArgExpr,
    FunctionArguments, JoinConstraint, JoinOperator, OrderByKind, SelectItem, SetExpr,
};

use crate::helpers::{
    WorkingColumn, WorkingSet, apply_assignments, apply_offset_limit, apply_order_by,
    compare_values, normalize_insert_values, project_aggregates, project_grouped_aggregates,
    project_rows, projection_has_aggregates, projection_has_non_aggregates, resolve_join_column,
    row_matches, row_matches_single_table,
};

#[derive(Debug, Clone)]
pub struct SqlExecutor {
    catalog: Catalog,
    rowstore: RowStore,
    indexes: Arc<RwLock<HashMap<String, BTreeIndex>>>,
    dirty_indexes: Arc<RwLock<HashSet<String>>>,
    transactions: Arc<TransactionManager>,
    index_dir: Option<Arc<PathBuf>>,
    index_recovery: Arc<RwLock<IndexRecoveryStats>>,
}

struct SelectPlan {
    source: PlannedSource,
    projection: Projection,
    filter: Option<FilterExpr>,
    group_by: Vec<ColumnRef>,
    order_by: Vec<OrderByExpr>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AstJoinKind {
    Inner,
    Left,
    Right,
    Full,
    Cross,
}

include!("validation.rs");
include!("explain_helpers.rs");
include!("ast_helpers.rs");
include!("index_types.rs");

include!("execution.rs");
include!("select.rs");
include!("indexes.rs");
include!("introspection.rs");
include!("advanced.rs");
