pub(crate) fn row_matches_single_table(
    definition: &TableDefinition,
    row: &Row,
    filter: &FilterExpr,
) -> Result<bool> {
    let columns = definition
        .columns
        .iter()
        .cloned()
        .map(|schema| WorkingColumn {
            schema,
            table_name: definition.name.clone(),
            table_alias: None,
        })
        .collect::<Vec<_>>();
    row_matches(&columns, row, filter)
}

pub(crate) fn row_matches(
    columns: &[WorkingColumn],
    row: &Row,
    filter: &FilterExpr,
) -> Result<bool> {
    match filter {
        FilterExpr::Comparison { column, op, value } => {
            let index = resolve_column_index(columns, column, "filter")?;
            Ok(row.values.get(index).is_some_and(|candidate| compare_values(candidate, value, *op)))
        }
        FilterExpr::IsNull { column, negated } => {
            let index = resolve_column_index(columns, column, "filter")?;
            let is_null = row.values.get(index).is_none_or(|value| matches!(value, Value::Null));
            Ok(if *negated { !is_null } else { is_null })
        }
        FilterExpr::And(left, right) => {
            Ok(row_matches(columns, row, left)? && row_matches(columns, row, right)?)
        }
        FilterExpr::Or(left, right) => {
            Ok(row_matches(columns, row, left)? || row_matches(columns, row, right)?)
        }
    }
}

pub(crate) fn validate_row_values(definition: &TableDefinition, values: &[Value]) -> Result<()> {
    if values.len() != definition.columns.len() {
        return Err(DbError::invalid_input(format!(
            "table '{}' expects {} values but received {}",
            definition.name,
            definition.columns.len(),
            values.len()
        )));
    }

    for (column, value) in definition.columns.iter().zip(values.iter()) {
        if matches!(value, Value::Null) {
            if !column.nullable {
                return Err(DbError::invalid_input(format!(
                    "column '{}' cannot be null",
                    column.name
                )));
            }
            continue;
        }

        if !value_matches_column_type(value, column.column_type) {
            return Err(DbError::invalid_input(format!(
                "column '{}' expects {:?} but received {:?}",
                column.name, column.column_type, value
            )));
        }
    }

    Ok(())
}

fn value_matches_column_type(value: &Value, column_type: ColumnType) -> bool {
    matches!(
        (column_type, value),
        (ColumnType::SmallInt, Value::SmallInt(_))
            | (ColumnType::Integer, Value::SmallInt(_) | Value::Integer(_))
            | (ColumnType::BigInt, Value::SmallInt(_) | Value::Integer(_) | Value::BigInt(_))
            | (ColumnType::Real, Value::Real(_))
            | (ColumnType::Double, Value::Real(_) | Value::Double(_))
            | (ColumnType::Numeric, Value::Numeric(_))
            | (ColumnType::Boolean, Value::Boolean(_))
            | (ColumnType::Text, Value::Text(_))
            | (ColumnType::Date, Value::Date(_) | Value::Text(_))
            | (ColumnType::Timestamp, Value::Timestamp(_) | Value::Text(_))
            | (ColumnType::Binary, Value::Binary(_))
            | (ColumnType::Json, Value::Json(_) | Value::Text(_))
            | (ColumnType::Uuid, Value::Uuid(_) | Value::Text(_))
            | (ColumnType::Null, Value::Null)
    )
}

pub(crate) fn compare_values(left: &Value, right: &Value, op: ComparisonOp) -> bool {
    match compare_ordering(left, right) {
        Some(Ordering::Equal) => {
            matches!(op, ComparisonOp::Eq | ComparisonOp::Gte | ComparisonOp::Lte)
        }
        Some(Ordering::Greater) => {
            matches!(op, ComparisonOp::Gt | ComparisonOp::Gte | ComparisonOp::NotEq)
        }
        Some(Ordering::Less) => {
            matches!(op, ComparisonOp::Lt | ComparisonOp::Lte | ComparisonOp::NotEq)
        }
        None => matches!(op, ComparisonOp::NotEq) && left != right,
    }
}

fn compare_ordering(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::SmallInt(left), Value::SmallInt(right)) => Some(left.cmp(right)),
        (Value::SmallInt(left), Value::Integer(right)) => Some(i32::from(*left).cmp(right)),
        (Value::Integer(left), Value::SmallInt(right)) => Some(left.cmp(&i32::from(*right))),
        (Value::SmallInt(left), Value::BigInt(right)) => Some(i64::from(*left).cmp(right)),
        (Value::BigInt(left), Value::SmallInt(right)) => Some(left.cmp(&i64::from(*right))),
        (Value::Integer(left), Value::Integer(right)) => Some(left.cmp(right)),
        (Value::Integer(left), Value::BigInt(right)) => Some(i64::from(*left).cmp(right)),
        (Value::BigInt(left), Value::Integer(right)) => Some(left.cmp(&i64::from(*right))),
        (Value::BigInt(left), Value::BigInt(right)) => Some(left.cmp(right)),
        (Value::Real(left), Value::Real(right)) => left.partial_cmp(right),
        (Value::Double(left), Value::Double(right)) => left.partial_cmp(right),
        (Value::Real(left), Value::Double(right)) => f64::from(*left).partial_cmp(right),
        (Value::Double(left), Value::Real(right)) => left.partial_cmp(&f64::from(*right)),
        (Value::Numeric(left), Value::Numeric(right)) => Some(left.cmp(right)),
        (Value::Boolean(left), Value::Boolean(right)) => Some(left.cmp(right)),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        (Value::Date(left), Value::Date(right)) => Some(left.cmp(right)),
        (Value::Timestamp(left), Value::Timestamp(right)) => Some(left.cmp(right)),
        (Value::Binary(left), Value::Binary(right)) => Some(left.cmp(right)),
        (Value::Json(left), Value::Json(right)) => Some(left.cmp(right)),
        (Value::Uuid(left), Value::Uuid(right)) => Some(left.cmp(right)),
        (Value::Null, Value::Null) => Some(Ordering::Equal),
        _ => None,
    }
}
