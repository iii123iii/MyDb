#[derive(Debug, Clone, PartialEq)]
pub enum PhysicalPlan {
    CreateTable {
        name: String,
        columns: Vec<db_types::ColumnSchema>,
        column_defaults: Vec<Option<Value>>,
        primary_key: Vec<String>,
    },
    CreateIndex {
        name: String,
        table: String,
        column: String,
        keys: Vec<IndexExpr>,
        unique: bool,
    },
    DropTable {
        name: String,
        if_exists: bool,
    },
    AlterTableAddColumn {
        table: String,
        column: db_types::ColumnSchema,
        default_value: Option<Value>,
    },
    AlterTableDropColumn {
        table: String,
        column: String,
        if_exists: bool,
    },
    AlterTableRenameColumn {
        table: String,
        old_column: String,
        new_column: String,
    },
    Insert {
        table: String,
        columns: Option<Vec<String>>,
        values: Vec<Value>,
    },
    InsertRows {
        table: String,
        columns: Option<Vec<String>>,
        rows: Vec<Vec<Value>>,
    },
    Select {
        source: Box<PlannedSource>,
        projection: Projection,
        filter: Option<FilterExpr>,
        group_by: Vec<ColumnRef>,
        order_by: Vec<OrderByExpr>,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    Update {
        table: String,
        assignments: Vec<(String, Value)>,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
    Delete {
        table: String,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
    Analyze {
        table: Option<String>,
    },
    Begin,
    Commit,
    Rollback,
    Explain {
        analyze: bool,
        query_plan: bool,
        plan: Box<PhysicalPlan>,
    },
    ShowTables,
    ShowSchema {
        table: String,
    },
    ShowIndexes {
        table: Option<String>,
    },
    Checkpoint,
    Vacuum,
    BackupStart {
        path: Option<String>,
    },
    BackupStatus,
    BackupFinish,
    ShowStorageStatus,
    ShowReplicationStatus,
    ShowCompatibility,
    AdvancedQuery(Box<sqlparser::ast::Query>),
    AdvancedInsert(Box<sqlparser::ast::Insert>),
    AdvancedUpdate(Box<sqlparser::ast::Update>),
    AdvancedDelete(Box<sqlparser::ast::Delete>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlannedSource {
    Table {
        table: TableRef,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
    NestedLoopJoin {
        left: PlannedTable,
        right: PlannedTable,
        on: JoinCondition,
        estimate: PlanEstimate,
    },
    IndexNestedLoopJoin {
        outer: PlannedTable,
        inner: PlannedTable,
        inner_index: String,
        on: JoinCondition,
        inner_first: bool,
        estimate: PlanEstimate,
    },
    HashJoin {
        left: PlannedTable,
        right: PlannedTable,
        on: JoinCondition,
        build_left: bool,
        estimate: PlanEstimate,
    },
    SortMergeJoin {
        left: PlannedTable,
        right: PlannedTable,
        on: JoinCondition,
        estimate: PlanEstimate,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedTable {
    pub table: TableRef,
    pub access: TableAccess,
    pub residual_filter: Option<FilterExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableAccess {
    Empty,
    FullScan {
        table: String,
        estimate: PlanEstimate,
    },
    IndexEq {
        table: String,
        index: String,
        value: Value,
        estimate: PlanEstimate,
    },
    IndexRange {
        table: String,
        index: String,
        lower: Option<RangeBound>,
        upper: Option<RangeBound>,
        estimate: PlanEstimate,
    },
    IndexOnly {
        table: String,
        index: String,
        value: Option<Value>,
        lower: Option<RangeBound>,
        upper: Option<RangeBound>,
        columns: Vec<String>,
        estimate: PlanEstimate,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanEstimate {
    pub rows: u64,
    pub cost: f64,
}

impl PlanEstimate {
    pub fn new(rows: u64, cost: f64) -> Self {
        Self { rows, cost }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeBound {
    pub value: Value,
    pub inclusive: bool,
}

#[derive(Debug, Clone)]
pub struct QueryPlanner {
    catalog: Catalog,
}
