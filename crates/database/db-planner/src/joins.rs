fn join_index(
    catalog: &Catalog,
    table: &TableRef,
    keys: &[JoinKeyPair],
) -> Result<Option<IndexDefinition>> {
    let columns = keys
        .iter()
        .map(|key| {
            if column_matches_table(&key.right, table) {
                Ok(key.right.column.clone())
            } else {
                Err(())
            }
        })
        .collect::<std::result::Result<Vec<_>, _>>();
    let Ok(columns) = columns else {
        return Ok(None);
    };
    catalog.find_index_prefix(&table.name, &columns)
}

fn index_first_column(column: &str) -> &str {
    column.split(',').next().unwrap_or(column).trim()
}
