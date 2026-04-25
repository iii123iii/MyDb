fn validate_unique_rows(
    index: &IndexDefinition,
    definition: &TableDefinition,
    rows: &[(u64, Row)],
) -> Result<()> {
    if !index.unique {
        return Ok(());
    }
    let mut seen = std::collections::BTreeSet::new();
    for (_, row) in rows {
        let value = index_value(definition, row, &index.column)?;
        if matches!(value, Value::Null) {
            continue;
        }
        let key = IndexKey::from(&value);
        if !seen.insert(key) {
            return Err(DbError::invalid_input(format!(
                "unique index '{}' violation on {}.{}",
                index.name, index.table, index.column
            )));
        }
    }
    Ok(())
}

fn table_working_columns(definition: &TableDefinition, table: &TableRef) -> Vec<WorkingColumn> {
    definition
        .columns
        .iter()
        .cloned()
        .map(|schema| WorkingColumn {
            schema,
            table_name: table.name.clone(),
            table_alias: table.alias.clone(),
        })
        .collect()
}

fn resolve_join_indices(
    left_columns: &[WorkingColumn],
    right_columns: &[WorkingColumn],
    on: &db_sql_parser::JoinCondition,
) -> Result<Vec<(usize, usize)>> {
    on.keys
        .iter()
        .map(|key| {
            Ok((
                resolve_join_column(left_columns, &key.left, "JOIN")?,
                resolve_join_column(right_columns, &key.right, "JOIN")?,
            ))
        })
        .collect()
}

fn rows_match_join_keys(left: &Row, right: &Row, indices: &[(usize, usize)]) -> bool {
    indices.iter().all(|(left_index, right_index)| {
        left.values.get(*left_index).zip(right.values.get(*right_index)).is_some_and(
            |(left, right)| compare_values(left, right, db_sql_parser::ComparisonOp::Eq),
        )
    })
}

fn join_key(row: &Row, indices: &[(usize, usize)], left_side: bool) -> String {
    indices
        .iter()
        .map(|(left, right)| {
            let index = if left_side { *left } else { *right };
            row.values.get(index).map(|value| format!("{value:?}")).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

fn rebuild_index_values(
    index: &BTreeIndex,
    definition: &TableDefinition,
    rows: Vec<(u64, Row)>,
    key_spec: &str,
) -> Result<()> {
    index.rebuild(
        rows.into_iter()
            .map(|(row_id, row)| {
                index_value(definition, &row, key_spec).map(|value| (value, row_id))
            })
            .collect::<Result<Vec<_>>>()?,
    )
}
