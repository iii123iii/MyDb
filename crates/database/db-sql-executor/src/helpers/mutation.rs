pub(crate) fn apply_offset_limit(rows: &mut Vec<Row>, offset: Option<usize>, limit: Option<usize>) {
    let offset = offset.unwrap_or(0);
    if offset >= rows.len() {
        rows.clear();
        return;
    }
    if offset > 0 {
        rows.drain(0..offset);
    }
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
}

pub(crate) fn apply_assignments(
    definition: &TableDefinition,
    mut row: Row,
    assignments: &[(String, Value)],
) -> Result<Row> {
    for (column, value) in assignments {
        let index = definition
            .columns
            .iter()
            .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
            .ok_or_else(|| DbError::invalid_input(format!("unknown update column '{column}'")))?;
        row.values[index] = value.clone();
    }
    validate_row_values(definition, &row.values)?;
    Ok(row)
}

pub(crate) fn projection_has_aggregates(projection: &Projection) -> bool {
    matches!(projection, Projection::Expressions(expressions) if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(_))))
}

pub(crate) fn projection_has_non_aggregates(projection: &Projection) -> bool {
    match projection {
        Projection::Wildcard => true,
        Projection::Expressions(expressions) => {
            expressions.iter().any(|expr| matches!(expr, SelectExpr::Column { .. }))
        }
    }
}
