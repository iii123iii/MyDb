pub struct SqlScript {
    pub statements: Vec<SqlStatementNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SqlStatementNode {
    pub original_sql: String,
    pub statement: Statement,
}

pub type SqlStatement = Statement;
pub type SqlExpr = FilterExpr;
pub type SqlDataType = ColumnType;
pub type SqlObjectName = String;
pub type BoundStatement = Statement;
pub type LogicalPlan = Statement;
pub type PhysicalPlan = Statement;

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionBatch {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    CreateTable {
        name: String,
        columns: Vec<ColumnSchema>,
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
        column: ColumnSchema,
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
        source: Box<SelectSource>,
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
        filter: Option<FilterExpr>,
    },
    Delete {
        table: String,
        filter: Option<FilterExpr>,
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
        statement: Box<Statement>,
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
pub enum SelectSource {
    Table(TableRef),
    InnerJoin { left: TableRef, right: TableRef, on: JoinCondition },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    pub name: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnRef {
    pub table: Option<String>,
    pub column: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexExpr {
    Column(String),
    Lower(String),
}

impl IndexExpr {
    pub fn display_name(&self) -> String {
        match self {
            Self::Column(column) => column.clone(),
            Self::Lower(column) => format!("lower({column})"),
        }
    }

    pub fn first_column(&self) -> &str {
        match self {
            Self::Column(column) | Self::Lower(column) => column,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Projection {
    Wildcard,
    Expressions(Vec<SelectExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelectExpr {
    Column { column: ColumnRef, alias: Option<String> },
    Aggregate(AggregateExpr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AggregateExpr {
    pub function: AggregateFunction,
    pub column: Option<ColumnRef>,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateFunction {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinCondition {
    pub keys: Vec<JoinKeyPair>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinKeyPair {
    pub left: ColumnRef,
    pub right: ColumnRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderByExpr {
    pub column: ColumnRef,
    pub asc: bool,
    pub nulls_first: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FilterExpr {
    Comparison { column: ColumnRef, op: ComparisonOp, value: Value },
    IsNull { column: ColumnRef, negated: bool },
    And(Box<FilterExpr>, Box<FilterExpr>),
    Or(Box<FilterExpr>, Box<FilterExpr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonOp {
    Eq,
    NotEq,
    Gt,
    Gte,
    Lt,
    Lte,
}
