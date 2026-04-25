fn statement_parameter_count(statement: &Statement) -> usize {
    match statement {
        Statement::CreateTable { column_defaults, .. } => {
            column_defaults.iter().flatten().map(value_parameter_count).max().unwrap_or(0)
        }
        Statement::DropTable { .. } => 0,
        Statement::AlterTableAddColumn { default_value, .. } => {
            default_value.as_ref().map(value_parameter_count).unwrap_or(0)
        }
        Statement::AlterTableDropColumn { .. } | Statement::AlterTableRenameColumn { .. } => 0,
        Statement::Insert { values, .. } => {
            values.iter().map(value_parameter_count).max().unwrap_or(0)
        }
        Statement::InsertRows { rows, .. } => {
            rows.iter().flat_map(|row| row.iter()).map(value_parameter_count).max().unwrap_or(0)
        }
        Statement::Select { filter, .. } => {
            filter.as_ref().map(filter_parameter_count).unwrap_or(0)
        }
        Statement::Update { assignments, filter, .. } => assignments
            .iter()
            .map(|(_, value)| value_parameter_count(value))
            .chain(filter.as_ref().map(filter_parameter_count))
            .max()
            .unwrap_or(0),
        Statement::Delete { filter, .. } => {
            filter.as_ref().map(filter_parameter_count).unwrap_or(0)
        }
        Statement::Analyze { .. } => 0,
        Statement::Explain { statement, .. } => statement_parameter_count(statement),
        Statement::CreateIndex { .. }
        | Statement::AdvancedQuery(_)
        | Statement::AdvancedInsert(_)
        | Statement::AdvancedUpdate(_)
        | Statement::AdvancedDelete(_)
        | Statement::Begin
        | Statement::Commit
        | Statement::Rollback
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
        | Statement::ShowCompatibility => 0,
    }
}

fn filter_parameter_count(filter: &FilterExpr) -> usize {
    match filter {
        FilterExpr::Comparison { value, .. } => value_parameter_count(value),
        FilterExpr::IsNull { .. } => 0,
        FilterExpr::And(left, right) | FilterExpr::Or(left, right) => {
            filter_parameter_count(left).max(filter_parameter_count(right))
        }
    }
}

fn value_parameter_count(value: &Value) -> usize {
    match value {
        Value::Parameter(index) => *index,
        _ => 0,
    }
}

fn bind_statement(statement: &Statement, params: &[Value]) -> Result<Statement> {
    Ok(match statement {
        Statement::CreateTable { name, columns, column_defaults, primary_key } => {
            Statement::CreateTable {
                name: name.clone(),
                columns: columns.clone(),
                column_defaults: column_defaults
                    .iter()
                    .map(|value| value.as_ref().map(|value| bind_value(value, params)).transpose())
                    .collect::<Result<Vec<_>>>()?,
                primary_key: primary_key.clone(),
            }
        }
        Statement::CreateIndex { name, table, column, keys, unique } => Statement::CreateIndex {
            name: name.clone(),
            table: table.clone(),
            column: column.clone(),
            keys: keys.clone(),
            unique: *unique,
        },
        Statement::DropTable { name, if_exists } => {
            Statement::DropTable { name: name.clone(), if_exists: *if_exists }
        }
        Statement::AlterTableAddColumn { table, column, default_value } => {
            Statement::AlterTableAddColumn {
                table: table.clone(),
                column: column.clone(),
                default_value: default_value
                    .as_ref()
                    .map(|value| bind_value(value, params))
                    .transpose()?,
            }
        }
        Statement::AlterTableDropColumn { table, column, if_exists } => {
            Statement::AlterTableDropColumn {
                table: table.clone(),
                column: column.clone(),
                if_exists: *if_exists,
            }
        }
        Statement::AlterTableRenameColumn { table, old_column, new_column } => {
            Statement::AlterTableRenameColumn {
                table: table.clone(),
                old_column: old_column.clone(),
                new_column: new_column.clone(),
            }
        }
        Statement::Insert { table, columns, values } => Statement::Insert {
            table: table.clone(),
            columns: columns.clone(),
            values: bind_values(values, params)?,
        },
        Statement::InsertRows { table, columns, rows } => Statement::InsertRows {
            table: table.clone(),
            columns: columns.clone(),
            rows: rows.iter().map(|row| bind_values(row, params)).collect::<Result<Vec<_>>>()?,
        },
        Statement::Select { source, projection, filter, group_by, order_by, limit, offset } => {
            Statement::Select {
                source: source.clone(),
                projection: projection.clone(),
                filter: filter.as_ref().map(|filter| bind_filter(filter, params)).transpose()?,
                group_by: group_by.clone(),
                order_by: order_by.clone(),
                limit: *limit,
                offset: *offset,
            }
        }
        Statement::Update { table, assignments, filter } => Statement::Update {
            table: table.clone(),
            assignments: assignments
                .iter()
                .map(|(column, value)| Ok((column.clone(), bind_value(value, params)?)))
                .collect::<Result<Vec<_>>>()?,
            filter: filter.as_ref().map(|filter| bind_filter(filter, params)).transpose()?,
        },
        Statement::Delete { table, filter } => Statement::Delete {
            table: table.clone(),
            filter: filter.as_ref().map(|filter| bind_filter(filter, params)).transpose()?,
        },
        Statement::Analyze { table } => Statement::Analyze { table: table.clone() },
        Statement::Begin => Statement::Begin,
        Statement::Commit => Statement::Commit,
        Statement::Rollback => Statement::Rollback,
        Statement::Explain { analyze, query_plan, statement } => Statement::Explain {
            analyze: *analyze,
            query_plan: *query_plan,
            statement: Box::new(bind_statement(statement, params)?),
        },
        Statement::ShowTables => Statement::ShowTables,
        Statement::ShowSchema { table } => Statement::ShowSchema { table: table.clone() },
        Statement::ShowIndexes { table } => Statement::ShowIndexes { table: table.clone() },
        Statement::Checkpoint => Statement::Checkpoint,
        Statement::Vacuum => Statement::Vacuum,
        Statement::BackupStart { path } => Statement::BackupStart { path: path.clone() },
        Statement::BackupStatus => Statement::BackupStatus,
        Statement::BackupFinish => Statement::BackupFinish,
        Statement::ShowStorageStatus => Statement::ShowStorageStatus,
        Statement::ShowReplicationStatus => Statement::ShowReplicationStatus,
        Statement::ShowCompatibility => Statement::ShowCompatibility,
        Statement::AdvancedQuery(query) => Statement::AdvancedQuery(query.clone()),
        Statement::AdvancedInsert(insert) => Statement::AdvancedInsert(insert.clone()),
        Statement::AdvancedUpdate(update) => Statement::AdvancedUpdate(update.clone()),
        Statement::AdvancedDelete(delete) => Statement::AdvancedDelete(delete.clone()),
    })
}

fn bind_filter(filter: &FilterExpr, params: &[Value]) -> Result<FilterExpr> {
    Ok(match filter {
        FilterExpr::Comparison { column, op, value } => FilterExpr::Comparison {
            column: column.clone(),
            op: *op,
            value: bind_value(value, params)?,
        },
        FilterExpr::IsNull { column, negated } => {
            FilterExpr::IsNull { column: column.clone(), negated: *negated }
        }
        FilterExpr::And(left, right) => FilterExpr::And(
            Box::new(bind_filter(left, params)?),
            Box::new(bind_filter(right, params)?),
        ),
        FilterExpr::Or(left, right) => FilterExpr::Or(
            Box::new(bind_filter(left, params)?),
            Box::new(bind_filter(right, params)?),
        ),
    })
}

fn bind_values(values: &[Value], params: &[Value]) -> Result<Vec<Value>> {
    values.iter().map(|value| bind_value(value, params)).collect()
}

fn bind_value(value: &Value, params: &[Value]) -> Result<Value> {
    match value {
        Value::Parameter(index) => params
            .get(index - 1)
            .cloned()
            .ok_or_else(|| DbError::invalid_input("prepared statement parameter missing")),
        value => Ok(value.clone()),
    }
}
