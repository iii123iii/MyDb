pub(crate) fn resolve_join_column(
    columns: &[WorkingColumn],
    column: &ColumnRef,
    context: &str,
) -> Result<usize> {
    resolve_column_index(columns, column, context)
}

pub(crate) fn resolve_column_index(
    columns: &[WorkingColumn],
    column: &ColumnRef,
    context: &str,
) -> Result<usize> {
    let matches = columns
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            candidate.schema.name.eq_ignore_ascii_case(&column.column)
                && match &column.table {
                    Some(table) => {
                        candidate.table_name.eq_ignore_ascii_case(table)
                            || candidate
                                .table_alias
                                .as_deref()
                                .is_some_and(|alias| alias.eq_ignore_ascii_case(table))
                    }
                    None => true,
                }
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [index] => Ok(*index),
        [] => Err(DbError::invalid_input(format!(
            "unknown {context} column '{}{}'",
            column.table.as_deref().map(|table| format!("{table}.")).unwrap_or_default(),
            column.column
        ))),
        _ => Err(DbError::invalid_input(format!("ambiguous {context} column '{}'", column.column))),
    }
}

fn source_label(column: &WorkingColumn) -> &str {
    column.table_alias.as_deref().unwrap_or(&column.table_name)
}
