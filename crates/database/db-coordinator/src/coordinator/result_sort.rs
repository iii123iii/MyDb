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
    let offset = offset.unwrap_or(0);
    if offset > 0 {
        rows.drain(..offset.min(rows.len()));
    }
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
}

fn projection_has_aggregates(projection: &Projection) -> bool {
    matches!(projection, Projection::Expressions(expressions) if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(_))))
}
