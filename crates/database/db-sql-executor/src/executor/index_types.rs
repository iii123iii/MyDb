pub struct IndexRebuildStats {
    pub indexes_rebuilt: usize,
    pub rows_indexed: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexRecoveryStats {
    pub format_version: u32,
    pub snapshots_loaded: usize,
    pub snapshots_persisted: usize,
    pub pending_dirty_indexes: usize,
    pub dirty_marker_rebuilds: usize,
    pub index_checkpoints: usize,
    pub fallback_rebuilds: usize,
    pub rows_indexed: usize,
    pub errors: usize,
    pub bytes_loaded: u64,
    pub bytes_persisted: u64,
    pub mode: String,
}

fn index_bound(bound: &RangeBound) -> IndexRangeBound {
    IndexRangeBound { key: IndexKey::from(&bound.value), inclusive: bound.inclusive }
}

fn index_prefix_values(
    definition: &TableDefinition,
    row: &Row,
    key_spec: &str,
    prefix_len: usize,
) -> Result<Vec<Value>> {
    key_spec
        .split(',')
        .map(str::trim)
        .take(prefix_len)
        .map(|key| {
            if let Some(column) = key.strip_prefix("lower(").and_then(|v| v.strip_suffix(')')) {
                match row.values.get(column_index(definition, column)?) {
                    Some(Value::Text(value)) => Ok(Value::Text(value.to_ascii_lowercase())),
                    Some(Value::Null) | None => Ok(Value::Null),
                    Some(_) => Err(DbError::invalid_input(
                        "lower() expression indexes support only TEXT columns",
                    )),
                }
            } else {
                Ok(row.values.get(column_index(definition, key)?).cloned().unwrap_or(Value::Null))
            }
        })
        .collect()
}

fn index_value(definition: &TableDefinition, row: &Row, key_spec: &str) -> Result<Value> {
    let mut parts = Vec::new();
    for key in key_spec.split(',').map(str::trim) {
        let value =
            if let Some(column) = key.strip_prefix("lower(").and_then(|v| v.strip_suffix(')')) {
                match row.values.get(column_index(definition, column)?) {
                    Some(Value::Text(value)) => Value::Text(value.to_ascii_lowercase()),
                    Some(Value::Null) | None => Value::Null,
                    Some(_) => {
                        return Err(DbError::invalid_input(
                            "lower() expression indexes support only TEXT columns",
                        ));
                    }
                }
            } else {
                row.values.get(column_index(definition, key)?).cloned().unwrap_or(Value::Null)
            };
        parts.push(value);
    }
    if parts.len() == 1 {
        return Ok(parts.remove(0));
    }
    Ok(Value::Text(
        parts.into_iter().map(|value| format!("{value:?}")).collect::<Vec<_>>().join("\u{1f}"),
    ))
}

fn column_index(definition: &TableDefinition, column: &str) -> Result<usize> {
    definition
        .columns
        .iter()
        .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
        .ok_or_else(|| {
            DbError::invalid_input(format!("unknown index column '{}.{}'", definition.name, column))
        })
}
