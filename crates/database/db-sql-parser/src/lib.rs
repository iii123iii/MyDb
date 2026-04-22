use db_common::{DbError, Result};
use db_types::{ColumnSchema, ColumnType, Value};
use sqlparser::ast::{
    BinaryOperator as SqlBinaryOperator, ColumnOption, DataType, Expr as AstExpr, FunctionArg,
    FunctionArgExpr, FunctionArguments, JoinConstraint, JoinOperator, OrderByKind, SelectItem,
    SetExpr, Statement as AstStatement, TableFactor, Value as SqlValue, ValueWithSpan,
};
use sqlparser::dialect::GenericDialect;
use sqlparser::parser::Parser;

#[derive(Debug, Clone, PartialEq)]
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
    },
    CreateIndex {
        name: String,
        table: String,
        column: String,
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

impl Statement {
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::CreateTable { .. }
                | Self::CreateIndex { .. }
                | Self::Insert { .. }
                | Self::InsertRows { .. }
                | Self::Update { .. }
                | Self::Delete { .. }
        )
    }
}

pub fn parse_sql(sql: &str) -> Result<Statement> {
    let mut script = parse_sql_script(sql)?;
    if script.statements.len() != 1 {
        return Err(DbError::query("only a single SQL statement is supported per request"));
    }
    Ok(script.statements.remove(0).statement)
}

pub fn parse_sql_script(sql: &str) -> Result<SqlScript> {
    let dialect = GenericDialect {};
    let statements = Parser::parse_sql(&dialect, sql)
        .map_err(|error| DbError::query(format!("SQL parse error: {error}")))?;
    if statements.is_empty() {
        return Err(DbError::query("expected a SQL statement"));
    }
    let statements = statements
        .into_iter()
        .map(|statement| {
            let original_sql = statement.to_string();
            parse_statement(statement).map(|statement| SqlStatementNode { original_sql, statement })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SqlScript { statements })
}

pub fn parse_execution_batch(sql: &str) -> Result<ExecutionBatch> {
    Ok(ExecutionBatch {
        statements: parse_sql_script(sql)?
            .statements
            .into_iter()
            .map(|statement| statement.statement)
            .collect(),
    })
}

fn parse_statement(statement: AstStatement) -> Result<Statement> {
    match statement {
        AstStatement::CreateTable(create) => parse_create_table(create),
        AstStatement::CreateIndex(create) => parse_create_index(create),
        AstStatement::Insert(insert) => parse_insert(insert),
        AstStatement::Query(query) => parse_select(*query),
        AstStatement::Update(update) => parse_update(update),
        AstStatement::Delete(delete) => parse_delete(delete),
        _ => Err(DbError::query("unsupported SQL statement for current engine slice")),
    }
}

fn parse_create_index(create: sqlparser::ast::CreateIndex) -> Result<Statement> {
    if create.unique {
        return Err(DbError::query("CREATE UNIQUE INDEX is not supported"));
    }
    if create.concurrently
        || create.if_not_exists
        || create.using.is_some()
        || !create.include.is_empty()
        || create.nulls_distinct.is_some()
        || !create.with.is_empty()
        || create.predicate.is_some()
        || !create.index_options.is_empty()
        || !create.alter_options.is_empty()
    {
        return Err(DbError::query("advanced CREATE INDEX options are not supported"));
    }
    let name = create
        .name
        .ok_or_else(|| DbError::query("CREATE INDEX requires an index name"))?
        .to_string();
    if create.columns.len() != 1 {
        return Err(DbError::query("CREATE INDEX supports exactly one column"));
    }
    let column = &create.columns[0];
    if column.operator_class.is_some()
        || column.column.options.asc.is_some()
        || column.column.options.nulls_first.is_some()
        || column.column.with_fill.is_some()
    {
        return Err(DbError::query("CREATE INDEX column options are not supported"));
    }
    let AstExpr::Identifier(identifier) = &column.column.expr else {
        return Err(DbError::query("CREATE INDEX supports only plain column names"));
    };
    Ok(Statement::CreateIndex {
        name,
        table: create.table_name.to_string(),
        column: identifier.value.clone(),
    })
}

fn parse_create_table(create: sqlparser::ast::CreateTable) -> Result<Statement> {
    if create.query.is_some() {
        return Err(DbError::query("CREATE TABLE AS is not supported"));
    }
    if create.columns.is_empty() {
        return Err(DbError::query("CREATE TABLE requires at least one column"));
    }

    let columns = create.columns.into_iter().map(parse_column).collect::<Result<Vec<_>>>()?;
    Ok(Statement::CreateTable { name: create.name.to_string(), columns })
}

fn parse_insert(insert: sqlparser::ast::Insert) -> Result<Statement> {
    if !insert.assignments.is_empty() {
        return Err(DbError::query("INSERT ... SET is not supported"));
    }

    let source = insert.source.ok_or_else(|| DbError::query("INSERT requires VALUES clause"))?;
    let rows = match *source.body {
        SetExpr::Values(values) => {
            if values.rows.is_empty() {
                return Err(DbError::query("INSERT requires at least one VALUES row"));
            }
            values.rows
        }
        _ => return Err(DbError::query("INSERT requires a VALUES clause")),
    };

    let rows = rows
        .into_iter()
        .map(|row| row.into_iter().map(parse_expr_as_value).collect::<Result<Vec<_>>>())
        .collect::<Result<Vec<_>>>()?;
    let columns = if insert.columns.is_empty() {
        None
    } else {
        Some(insert.columns.into_iter().map(|column| column.value).collect())
    };
    if rows.len() == 1 {
        Ok(Statement::Insert {
            table: insert.table.to_string(),
            columns,
            values: rows.into_iter().next().unwrap_or_default(),
        })
    } else {
        Ok(Statement::InsertRows { table: insert.table.to_string(), columns, rows })
    }
}

fn parse_select(query: sqlparser::ast::Query) -> Result<Statement> {
    let select = match *query.body {
        SetExpr::Select(select) => select,
        _ => return Err(DbError::query("only simple SELECT statements are supported")),
    };
    if select.from.len() != 1 {
        return Err(DbError::query("SELECT supports exactly one FROM item"));
    }
    if select.distinct.is_some() {
        return Err(DbError::query("SELECT DISTINCT is not supported"));
    }
    if select.having.is_some() {
        return Err(DbError::query("HAVING is not supported"));
    }

    let from = &select.from[0];
    if from.joins.len() > 1 {
        return Err(DbError::query("SELECT supports at most one INNER JOIN"));
    }
    let source = parse_select_source(&from.relation, &from.joins)?;
    let projection = parse_projection(&select.projection)?;
    let filter = select.selection.map(parse_filter_expr).transpose()?;
    let order_by = parse_order_by(query.order_by)?;
    let (limit, offset) = parse_limit(query.limit_clause)?;
    Ok(Statement::Select { source: Box::new(source), projection, filter, order_by, limit, offset })
}

fn parse_select_source(
    relation: &TableFactor,
    joins: &[sqlparser::ast::Join],
) -> Result<SelectSource> {
    let left = parse_table_ref(relation)?;
    if joins.is_empty() {
        return Ok(SelectSource::Table(left));
    }

    let join = &joins[0];
    let constraint = match &join.join_operator {
        JoinOperator::Join(constraint) | JoinOperator::Inner(constraint) => constraint,
        _ => return Err(DbError::query("only INNER JOIN is supported")),
    };

    let JoinConstraint::On(expr) = constraint else {
        return Err(DbError::query("JOIN requires an ON column equality condition"));
    };

    Ok(SelectSource::InnerJoin {
        left,
        right: parse_table_ref(&join.relation)?,
        on: parse_join_condition(expr.clone())?,
    })
}

fn parse_join_condition(expr: AstExpr) -> Result<JoinCondition> {
    match expr {
        AstExpr::BinaryOp { left, op: SqlBinaryOperator::Eq, right } => {
            let left = parse_column_reference(&left)
                .ok_or_else(|| DbError::query("JOIN ON requires a column equality condition"))?;
            let right = parse_column_reference(&right)
                .ok_or_else(|| DbError::query("JOIN ON requires a column equality condition"))?;
            Ok(JoinCondition { left, right })
        }
        AstExpr::Nested(expr) => parse_join_condition(*expr),
        _ => Err(DbError::query("JOIN ON requires a column equality condition")),
    }
}

fn parse_table_ref(relation: &TableFactor) -> Result<TableRef> {
    match relation {
        TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_hints,
        } => {
            if args.is_some()
                || !with_hints.is_empty()
                || version.is_some()
                || *with_ordinality
                || !partitions.is_empty()
                || json_path.is_some()
                || sample.is_some()
                || !index_hints.is_empty()
            {
                return Err(DbError::query("unsupported table reference"));
            }
            Ok(TableRef {
                name: name.to_string(),
                alias: alias.as_ref().map(|alias| alias.name.value.clone()),
            })
        }
        _ => Err(DbError::query("unsupported table reference")),
    }
}

fn parse_update(update: sqlparser::ast::Update) -> Result<Statement> {
    if !update.table.joins.is_empty() {
        return Err(DbError::query("UPDATE JOIN is not supported"));
    }
    if update.from.is_some() || update.returning.is_some() || update.limit.is_some() {
        return Err(DbError::query("advanced UPDATE forms are not supported"));
    }
    let table = table_factor_name(&update.table.relation)?;
    let assignments = update
        .assignments
        .into_iter()
        .map(|assignment| {
            let column = match assignment.target {
                sqlparser::ast::AssignmentTarget::ColumnName(object_name) => object_name
                    .0
                    .last()
                    .and_then(|part| part.as_ident())
                    .map(|ident| ident.value.clone())
                    .ok_or_else(|| DbError::query("UPDATE assignment missing target column"))?,
                sqlparser::ast::AssignmentTarget::Tuple(_) => {
                    return Err(DbError::query("tuple UPDATE assignments are not supported"));
                }
            };
            Ok((column, parse_expr_as_value(assignment.value)?))
        })
        .collect::<Result<Vec<_>>>()?;
    if assignments.is_empty() {
        return Err(DbError::query("UPDATE requires at least one assignment"));
    }
    let filter = update.selection.map(parse_filter_expr).transpose()?;
    Ok(Statement::Update { table, assignments, filter })
}

fn parse_delete(delete: sqlparser::ast::Delete) -> Result<Statement> {
    if delete.using.is_some() {
        return Err(DbError::query("DELETE USING is not supported"));
    }
    if !delete.tables.is_empty() {
        return Err(DbError::query("multi-table DELETE is not supported"));
    }
    if !delete.order_by.is_empty() || delete.limit.is_some() {
        return Err(DbError::query("DELETE ORDER BY/LIMIT is not supported"));
    }

    let table = delete.from.to_string().trim_start_matches("FROM ").trim().to_string();
    if table.is_empty() {
        return Err(DbError::query("DELETE requires a table name"));
    }

    let filter = delete.selection.map(parse_filter_expr).transpose()?;
    Ok(Statement::Delete { table, filter })
}

fn parse_projection(items: &[SelectItem]) -> Result<Projection> {
    if items.len() == 1 && matches!(items[0], SelectItem::Wildcard(_)) {
        return Ok(Projection::Wildcard);
    }

    let expressions = items
        .iter()
        .map(|item| match item {
            SelectItem::UnnamedExpr(expr) => parse_select_expr(expr.clone(), None),
            SelectItem::ExprWithAlias { expr, alias } => {
                parse_select_expr(expr.clone(), Some(alias.value.clone()))
            }
            _ => Err(DbError::query("unsupported SELECT projection item")),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Projection::Expressions(expressions))
}

fn parse_select_expr(expr: AstExpr, alias: Option<String>) -> Result<SelectExpr> {
    if let Some(column) = parse_column_reference(&expr) {
        return Ok(SelectExpr::Column { column, alias });
    }
    if let AstExpr::Function(function) = expr {
        return Ok(SelectExpr::Aggregate(parse_aggregate_expr(function, alias)?));
    }
    Err(DbError::query("unsupported SELECT projection expression"))
}

fn parse_aggregate_expr(
    function_call: sqlparser::ast::Function,
    alias: Option<String>,
) -> Result<AggregateExpr> {
    if function_call.uses_odbc_syntax
        || !matches!(function_call.parameters, FunctionArguments::None)
        || function_call.filter.is_some()
        || function_call.null_treatment.is_some()
        || function_call.over.is_some()
        || !function_call.within_group.is_empty()
    {
        return Err(DbError::query("unsupported aggregate expression"));
    }

    let name = function_call
        .name
        .0
        .last()
        .and_then(|part| part.as_ident())
        .map(|ident| ident.value.to_ascii_uppercase())
        .ok_or_else(|| DbError::query("aggregate function name is missing"))?;
    let function = match name.as_str() {
        "COUNT" => AggregateFunction::Count,
        "SUM" => AggregateFunction::Sum,
        "AVG" => AggregateFunction::Avg,
        "MIN" => AggregateFunction::Min,
        "MAX" => AggregateFunction::Max,
        _ => return Err(DbError::query("unsupported aggregate function")),
    };

    let args = match &function_args(function_call.args)?[..] {
        [FunctionArgExpr::Wildcard] if matches!(function, AggregateFunction::Count) => None,
        [FunctionArgExpr::Expr(expr)] => Some(
            parse_column_reference(expr)
                .ok_or_else(|| DbError::query("aggregate functions require a column argument"))?,
        ),
        _ => return Err(DbError::query("unsupported aggregate arguments")),
    };
    if args.is_none() && !matches!(function, AggregateFunction::Count) {
        return Err(DbError::query("only COUNT supports wildcard arguments"));
    }

    Ok(AggregateExpr { function, column: args, alias })
}

fn function_args(arguments: FunctionArguments) -> Result<Vec<FunctionArgExpr>> {
    let FunctionArguments::List(arguments) = arguments else {
        return Err(DbError::query("unsupported function argument form"));
    };
    if arguments.duplicate_treatment.is_some() || !arguments.clauses.is_empty() {
        return Err(DbError::query("unsupported function argument form"));
    }
    arguments
        .args
        .into_iter()
        .map(|arg| match arg {
            FunctionArg::Unnamed(arg) => Ok(arg),
            _ => Err(DbError::query("unsupported function argument form")),
        })
        .collect()
}

fn parse_order_by(order_by: Option<sqlparser::ast::OrderBy>) -> Result<Vec<OrderByExpr>> {
    let Some(order_by) = order_by else {
        return Ok(Vec::new());
    };
    if order_by.interpolate.is_some() {
        return Err(DbError::query("unsupported ORDER BY clause"));
    }
    let OrderByKind::Expressions(expressions) = order_by.kind else {
        return Err(DbError::query("unsupported ORDER BY clause"));
    };
    expressions
        .into_iter()
        .map(|expr| {
            if expr.with_fill.is_some() {
                return Err(DbError::query("unsupported ORDER BY clause"));
            }
            let column = parse_column_reference(&expr.expr)
                .ok_or_else(|| DbError::query("ORDER BY supports only column references"))?;
            Ok(OrderByExpr {
                column,
                asc: expr.options.asc.unwrap_or(true),
                nulls_first: expr.options.nulls_first,
            })
        })
        .collect()
}

fn parse_limit(
    limit: Option<sqlparser::ast::LimitClause>,
) -> Result<(Option<usize>, Option<usize>)> {
    let Some(limit) = limit else {
        return Ok((None, None));
    };
    match limit {
        sqlparser::ast::LimitClause::LimitOffset { limit, offset, limit_by } => {
            if !limit_by.is_empty() {
                return Err(DbError::query("LIMIT BY is not supported"));
            }
            Ok((
                limit.map(parse_non_negative_usize).transpose()?,
                offset.map(|offset| parse_non_negative_usize(offset.value)).transpose()?,
            ))
        }
        sqlparser::ast::LimitClause::OffsetCommaLimit { offset, limit } => {
            Ok((Some(parse_non_negative_usize(limit)?), Some(parse_non_negative_usize(offset)?)))
        }
    }
}

fn parse_non_negative_usize(expr: AstExpr) -> Result<usize> {
    match parse_expr_as_value(expr)? {
        Value::Integer(value) if value >= 0 => Ok(value as usize),
        Value::BigInt(value) if value >= 0 => Ok(value as usize),
        _ => Err(DbError::query("LIMIT/OFFSET must be a non-negative integer")),
    }
}

fn parse_column(column: sqlparser::ast::ColumnDef) -> Result<ColumnSchema> {
    let nullable =
        !column.options.into_iter().any(|option| matches!(option.option, ColumnOption::NotNull));
    Ok(ColumnSchema {
        name: column.name.value,
        column_type: parse_column_type(&column.data_type)?,
        nullable,
    })
}

fn parse_column_type(data_type: &DataType) -> Result<ColumnType> {
    match data_type {
        DataType::SmallInt(_) => Ok(ColumnType::SmallInt),
        DataType::Int(_) | DataType::Integer(_) => Ok(ColumnType::Integer),
        DataType::BigInt(_) => Ok(ColumnType::BigInt),
        DataType::Float(_) | DataType::Real => Ok(ColumnType::Real),
        DataType::Double(_) | DataType::DoublePrecision => Ok(ColumnType::Double),
        DataType::Decimal(_) | DataType::Numeric(_) => Ok(ColumnType::Numeric),
        DataType::Bool | DataType::Boolean => Ok(ColumnType::Boolean),
        DataType::Text | DataType::String(_) | DataType::Varchar(_) | DataType::Char(_) => {
            Ok(ColumnType::Text)
        }
        DataType::Date => Ok(ColumnType::Date),
        DataType::Timestamp(_, _) => Ok(ColumnType::Timestamp),
        DataType::Bytea => Ok(ColumnType::Binary),
        DataType::JSON | DataType::JSONB => Ok(ColumnType::Json),
        DataType::Uuid => Ok(ColumnType::Uuid),
        _ => Err(DbError::query(format!("unsupported column type '{data_type}'"))),
    }
}

fn parse_filter_expr(expr: AstExpr) -> Result<FilterExpr> {
    match expr {
        AstExpr::BinaryOp { left, op, right } => match op {
            SqlBinaryOperator::And => Ok(FilterExpr::And(
                Box::new(parse_filter_expr(*left)?),
                Box::new(parse_filter_expr(*right)?),
            )),
            SqlBinaryOperator::Or => Ok(FilterExpr::Or(
                Box::new(parse_filter_expr(*left)?),
                Box::new(parse_filter_expr(*right)?),
            )),
            _ => parse_comparison(*left, op, *right),
        },
        AstExpr::Nested(expr) => parse_filter_expr(*expr),
        _ => Err(DbError::query("unsupported WHERE expression")),
    }
}

fn parse_comparison(left: AstExpr, op: SqlBinaryOperator, right: AstExpr) -> Result<FilterExpr> {
    let op = match op {
        SqlBinaryOperator::Eq => ComparisonOp::Eq,
        SqlBinaryOperator::NotEq => ComparisonOp::NotEq,
        SqlBinaryOperator::Gt => ComparisonOp::Gt,
        SqlBinaryOperator::GtEq => ComparisonOp::Gte,
        SqlBinaryOperator::Lt => ComparisonOp::Lt,
        SqlBinaryOperator::LtEq => ComparisonOp::Lte,
        _ => return Err(DbError::query("unsupported WHERE comparison operator")),
    };

    if let Some(column) = parse_column_reference(&left) {
        return Ok(FilterExpr::Comparison { column, op, value: parse_expr_as_value(right)? });
    }
    if let Some(column) = parse_column_reference(&right) {
        return Ok(FilterExpr::Comparison {
            column,
            op: reverse_comparison(op),
            value: parse_expr_as_value(left)?,
        });
    }

    Err(DbError::query("WHERE comparisons must compare a column to a literal"))
}

fn parse_column_reference(expr: &AstExpr) -> Option<ColumnRef> {
    match expr {
        AstExpr::Identifier(ident) => Some(ColumnRef { table: None, column: ident.value.clone() }),
        AstExpr::CompoundIdentifier(parts) => parts.split_last().map(|(column, rest)| ColumnRef {
            table: rest.last().map(|part| part.value.clone()),
            column: column.value.clone(),
        }),
        AstExpr::Nested(expr) => parse_column_reference(expr),
        _ => None,
    }
}

fn reverse_comparison(op: ComparisonOp) -> ComparisonOp {
    match op {
        ComparisonOp::Eq => ComparisonOp::Eq,
        ComparisonOp::NotEq => ComparisonOp::NotEq,
        ComparisonOp::Gt => ComparisonOp::Lt,
        ComparisonOp::Gte => ComparisonOp::Lte,
        ComparisonOp::Lt => ComparisonOp::Gt,
        ComparisonOp::Lte => ComparisonOp::Gte,
    }
}

fn parse_expr_as_value(expr: AstExpr) -> Result<Value> {
    match expr {
        AstExpr::Value(value) => parse_value(value),
        AstExpr::UnaryOp { op, expr } if op.to_string() == "-" => match parse_expr_as_value(*expr)?
        {
            Value::Integer(value) => Ok(Value::Integer(-value)),
            Value::BigInt(value) => Ok(Value::BigInt(-value)),
            _ => Err(DbError::query("unsupported negative literal")),
        },
        AstExpr::Nested(expr) => parse_expr_as_value(*expr),
        _ => Err(DbError::query("expected a literal value")),
    }
}

fn parse_value(value: ValueWithSpan) -> Result<Value> {
    match value.value {
        SqlValue::Null => Ok(Value::Null),
        SqlValue::Boolean(value) => Ok(Value::Boolean(value)),
        SqlValue::SingleQuotedString(value)
        | SqlValue::DoubleQuotedString(value)
        | SqlValue::TripleSingleQuotedString(value)
        | SqlValue::TripleDoubleQuotedString(value)
        | SqlValue::EscapedStringLiteral(value)
        | SqlValue::UnicodeStringLiteral(value) => Ok(Value::Text(value)),
        SqlValue::Number(value, _) => {
            if let Ok(value) = value.parse::<i32>() {
                return Ok(Value::Integer(value));
            }
            if let Ok(value) = value.parse::<i64>() {
                return Ok(Value::BigInt(value));
            }
            Err(DbError::query(format!("unsupported numeric literal '{value}'")))
        }
        _ => Err(DbError::query(format!("unsupported literal '{value}'"))),
    }
}

fn table_factor_name(relation: &TableFactor) -> Result<String> {
    Ok(parse_table_ref(relation)?.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_create_table() {
        let statement =
            parse_sql("CREATE TABLE users (id INT NOT NULL, name TEXT);").expect("parse");
        match statement {
            Statement::CreateTable { name, columns } => {
                assert_eq!(name, "users");
                assert_eq!(columns.len(), 2);
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_create_index() {
        let statement = parse_sql("CREATE INDEX idx_users_name ON users (name);").expect("parse");
        assert_eq!(
            statement,
            Statement::CreateIndex {
                name: "idx_users_name".to_string(),
                table: "users".to_string(),
                column: "name".to_string(),
            }
        );

        let error = parse_sql("CREATE UNIQUE INDEX idx_users_name ON users (name);")
            .expect_err("unique unsupported");
        assert!(error.to_string().contains("UNIQUE"));
    }

    #[test]
    fn parses_select_with_where() {
        let statement =
            parse_sql("SELECT * FROM users WHERE id = 7 AND name = 'alice';").expect("parse");
        match statement {
            Statement::Select {
                source,
                projection: Projection::Wildcard,
                filter: Some(FilterExpr::And(_, _)),
                order_by,
                limit: None,
                offset: None,
            } if matches!(source.as_ref(), SelectSource::Table(TableRef { name, .. }) if name == "users") =>
            {
                assert!(order_by.is_empty());
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_delete_with_comparison() {
        let statement = parse_sql("DELETE FROM users WHERE id >= 10;").expect("parse");
        match statement {
            Statement::Delete {
                table,
                filter: Some(FilterExpr::Comparison { column, op: ComparisonOp::Gte, value }),
            } => {
                assert_eq!(table, "users");
                assert_eq!(column.column, "id");
                assert_eq!(value, Value::Integer(10));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn rejects_distinct_instead_of_ignoring_it() {
        let error =
            parse_sql("SELECT DISTINCT name FROM users;").expect_err("distinct unsupported");
        assert!(error.to_string().contains("DISTINCT"));
    }

    #[test]
    fn parses_order_by_offset_aggregate_and_join() {
        let statement =
            parse_sql("SELECT id, name FROM users ORDER BY name DESC, id OFFSET 2 LIMIT 5;")
                .expect("parse select");
        match statement {
            Statement::Select {
                projection: Projection::Expressions(expressions),
                order_by,
                limit: Some(5),
                offset: Some(2),
                ..
            } => {
                assert_eq!(expressions.len(), 2);
                assert_eq!(order_by.len(), 2);
                assert!(!order_by[0].asc);
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement = parse_sql("SELECT COUNT(*), MAX(users.id) AS max_id FROM users;")
            .expect("parse aggregate");
        match statement {
            Statement::Select { projection: Projection::Expressions(expressions), .. } => {
                assert!(matches!(expressions[0], SelectExpr::Aggregate(_)));
                assert!(matches!(expressions[1], SelectExpr::Aggregate(_)));
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement = parse_sql(
            "SELECT u.id, p.title FROM users AS u INNER JOIN posts AS p ON u.id = p.user_id;",
        )
        .expect("parse join");
        match statement {
            Statement::Select { source, .. } => {
                let SelectSource::InnerJoin { left, right, on } = source.as_ref() else {
                    panic!("unexpected source: {source:?}");
                };
                assert_eq!(left.alias.as_deref(), Some("u"));
                assert_eq!(right.alias.as_deref(), Some("p"));
                assert_eq!(on.left.table.as_deref(), Some("u"));
                assert_eq!(on.right.column, "user_id");
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_update() {
        let statement =
            parse_sql("UPDATE users SET name = 'bob' WHERE id = 1;").expect("parse update");
        match statement {
            Statement::Update { table, assignments, .. } => {
                assert_eq!(table, "users");
                assert_eq!(assignments.len(), 1);
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_script_and_multi_row_insert() {
        let script = parse_sql_script(
            "CREATE TABLE users (id INT NOT NULL); INSERT INTO users VALUES (1), (2);",
        )
        .expect("parse script");
        assert_eq!(script.statements.len(), 2);
        assert!(matches!(
            script.statements[1].statement,
            Statement::InsertRows { ref rows, .. } if rows.len() == 2
        ));
    }
}
