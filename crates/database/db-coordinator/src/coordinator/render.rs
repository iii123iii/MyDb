fn statement_table(statement: &Statement) -> Option<&str> {
    match statement {
        Statement::CreateTable { name, .. } => Some(name),
        Statement::CreateIndex { table, .. } => Some(table),
        Statement::DropTable { name, .. } => Some(name),
        Statement::Insert { table, .. }
        | Statement::InsertRows { table, .. }
        | Statement::AlterTableAddColumn { table, .. }
        | Statement::AlterTableDropColumn { table, .. }
        | Statement::AlterTableRenameColumn { table, .. }
        | Statement::Update { table, .. }
        | Statement::Delete { table, .. } => Some(table),
        Statement::Select { source, .. } => match source.as_ref() {
            SelectSource::Table(table) => Some(&table.name),
            SelectSource::InnerJoin { .. } => None,
        },
        Statement::Begin | Statement::Commit | Statement::Rollback => None,
        Statement::Explain { statement, .. } => statement_table(statement),
        Statement::Analyze { table } => table.as_deref(),
        Statement::ShowTables
        | Statement::ShowSchema { .. }
        | Statement::ShowIndexes { .. }
        | Statement::Checkpoint
        | Statement::Vacuum
        | Statement::BackupStart { .. }
        | Statement::BackupStatus
        | Statement::BackupFinish
        | Statement::ShowStorageStatus
        | Statement::ShowReplicationStatus
        | Statement::ShowCompatibility => {
            None
        }
        Statement::AdvancedQuery(_)
        | Statement::AdvancedInsert(_)
        | Statement::AdvancedUpdate(_)
        | Statement::AdvancedDelete(_) => None,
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
        Statement::CreateTable { .. }
        | Statement::CreateIndex { .. }
        | Statement::DropTable { .. }
        | Statement::AlterTableAddColumn { .. }
        | Statement::AlterTableDropColumn { .. }
        | Statement::AlterTableRenameColumn { .. }
        | Statement::AdvancedQuery(_)
        | Statement::AdvancedInsert(_)
        | Statement::AdvancedUpdate(_)
        | Statement::AdvancedDelete(_)
        | Statement::Begin
        | Statement::Commit
        | Statement::Rollback
        | Statement::Explain { .. }
        | Statement::Analyze { .. }
        | Statement::ShowTables
        | Statement::ShowSchema { .. }
        | Statement::ShowIndexes { .. }
        | Statement::Checkpoint
        | Statement::Vacuum
        | Statement::BackupStart { .. }
        | Statement::BackupStatus
        | Statement::BackupFinish
        | Statement::ShowStorageStatus
        | Statement::ShowReplicationStatus
        | Statement::ShowCompatibility => None,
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
    let Statement::Select { source, projection, filter, group_by, order_by, .. } = statement else {
        return Err(DbError::query("expected SELECT statement"));
    };
    Ok(Statement::Select {
        source: source.clone(),
        projection: projection.clone(),
        filter: filter.clone(),
        group_by: group_by.clone(),
        order_by: order_by.clone(),
        limit: None,
        offset: None,
    })
}

fn render_select_without_pagination(statement: &Statement) -> Result<String> {
    let Statement::Select { source, projection, filter, group_by, order_by, .. } = statement else {
        return Err(DbError::query("expected SELECT statement"));
    };
    let mut sql =
        format!("SELECT {} FROM {}", render_projection(projection)?, render_select_source(source));
    if let Some(filter) = filter {
        sql.push_str(" WHERE ");
        sql.push_str(&render_filter_expr(filter));
    }
    if !group_by.is_empty() {
        sql.push_str(" GROUP BY ");
        sql.push_str(&group_by.iter().map(render_column_ref).collect::<Vec<_>>().join(", "));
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
        Value::Parameter(index) => format!("${index}"),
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
