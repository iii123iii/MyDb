fn reverse_join_condition(on: &JoinCondition) -> JoinCondition {
    JoinCondition {
        keys: on
            .keys
            .iter()
            .map(|key| JoinKeyPair { left: key.right.clone(), right: key.left.clone() })
            .collect(),
    }
}

fn column_matches_table(column: &ColumnRef, table: &TableRef) -> bool {
    column.table.as_deref().is_none_or(|qualifier| {
        qualifier.eq_ignore_ascii_case(&table.name)
            || table.alias.as_deref().is_some_and(|alias| alias.eq_ignore_ascii_case(qualifier))
    })
}

fn join_ordered_by_index(
    catalog: &Catalog,
    left: &TableRef,
    right: &TableRef,
    on: &JoinCondition,
) -> Result<bool> {
    let left_columns = on.keys.iter().map(|key| key.left.column.clone()).collect::<Vec<_>>();
    let right_columns = on.keys.iter().map(|key| key.right.column.clone()).collect::<Vec<_>>();
    Ok(catalog.find_index_prefix(&left.name, &left_columns)?.is_some()
        && catalog.find_index_prefix(&right.name, &right_columns)?.is_some())
}

fn projection_column_vec(projection: &Projection) -> Vec<ColumnRef> {
    match projection {
        Projection::Expressions(expressions) => expressions
            .iter()
            .filter_map(|expr| match expr {
                SelectExpr::Column { column, .. } => Some(column.clone()),
                SelectExpr::Aggregate(_) => None,
            })
            .collect(),
        Projection::Wildcard => Vec::new(),
    }
}

fn index_covers(
    table: Option<&TableRef>,
    index: &IndexDefinition,
    projected_columns: &[ColumnRef],
    order_by: &[OrderByExpr],
) -> bool {
    let Some(table) = table else {
        return false;
    };
    if projected_columns.is_empty() {
        return false;
    }
    let keys = index_key_columns(&index.column);
    projected_columns.iter().chain(order_by.iter().map(|order| &order.column)).all(|column| {
        column_matches_table(column, table)
            && keys.iter().any(|key| key.eq_ignore_ascii_case(&column.column))
    })
}

fn index_key_columns(column: &str) -> Vec<String> {
    column
        .split(',')
        .map(str::trim)
        .map(|key| {
            key.strip_prefix("lower(")
                .and_then(|value| value.strip_suffix(')'))
                .unwrap_or(key)
                .to_string()
        })
        .collect()
}
