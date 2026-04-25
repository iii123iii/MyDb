pub(crate) fn normalize_insert_values(
    definition: &TableDefinition,
    columns: Option<&[String]>,
    values: Vec<Value>,
) -> Result<Vec<Value>> {
    let Some(columns) = columns else {
        validate_row_values(definition, &values)?;
        return Ok(values);
    };
    if columns.len() != values.len() {
        return Err(DbError::invalid_input("INSERT column count does not match values count"));
    }
    let mut mapped = definition
        .column_defaults
        .iter()
        .map(|default| default.clone().unwrap_or(Value::Null))
        .collect::<Vec<_>>();
    if mapped.len() != definition.columns.len() {
        mapped = vec![Value::Null; definition.columns.len()];
    }
    for (column, value) in columns.iter().zip(values.into_iter()) {
        let index = definition
            .columns
            .iter()
            .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
            .ok_or_else(|| DbError::invalid_input(format!("unknown insert column '{column}'")))?;
        mapped[index] = value;
    }
    validate_row_values(definition, &mapped)?;
    Ok(mapped)
}
