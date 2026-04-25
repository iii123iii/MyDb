fn merge_aggregate_results(projection: &Projection, results: Vec<ResultSet>) -> Result<ResultSet> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query(
            "distributed aggregate fan-out requires explicit aggregate expressions",
        ));
    };
    if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(aggregate) if aggregate.function == AggregateFunction::Avg)) {
        return Err(DbError::query("distributed AVG fan-out is not supported yet"));
    }
    let columns = results.first().map(|result| result.columns.clone()).unwrap_or_default();
    let mut merged = Vec::with_capacity(expressions.len());
    for (index, expression) in expressions.iter().enumerate() {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        let values = results
            .iter()
            .filter_map(|result| result.rows.first())
            .filter_map(|row| row.values.get(index))
            .cloned()
            .collect::<Vec<_>>();
        merged.push(merge_aggregate_value(aggregate.function, &values)?);
    }
    Ok(ResultSet { columns, rows: vec![db_types::Row { values: merged }], affected_rows: 0 })
}

fn merge_partial_aggregate_results(
    projection: &Projection,
    local: ResultSet,
    remotes: Vec<ResultSet>,
) -> Result<ResultSet> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query("aggregate fan-out requires explicit projection"));
    };
    let mut shards = Vec::with_capacity(remotes.len() + 1);
    shards.push(local);
    shards.extend(remotes);
    let mut values = Vec::with_capacity(expressions.len());
    let mut partial_index = 0;
    for expression in expressions {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        match aggregate.function {
            AggregateFunction::Avg => {
                let mut total_count = 0_i64;
                let mut total_sum = 0_i64;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        total_count +=
                            numeric_value(row.values.get(partial_index).unwrap_or(&Value::Null))?;
                        total_sum += numeric_value(
                            row.values.get(partial_index + 1).unwrap_or(&Value::Null),
                        )?;
                    }
                }
                values.push(if total_count == 0 {
                    Value::Null
                } else {
                    Value::BigInt(total_sum / total_count)
                });
                partial_index += 2;
            }
            AggregateFunction::Count | AggregateFunction::Sum => {
                let mut total = 0_i64;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        total +=
                            numeric_value(row.values.get(partial_index).unwrap_or(&Value::Null))?;
                    }
                }
                values.push(Value::BigInt(total));
                partial_index += 1;
            }
            AggregateFunction::Min => {
                let mut min_value = None;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        let value = row.values.get(partial_index).cloned().unwrap_or(Value::Null);
                        if matches!(value, Value::Null) {
                            continue;
                        }
                        min_value = Some(match min_value {
                            Some(current) if compare_result_values(&current, &value).is_lt() => {
                                current
                            }
                            _ => value,
                        });
                    }
                }
                values.push(min_value.unwrap_or(Value::Null));
                partial_index += 1;
            }
            AggregateFunction::Max => {
                let mut max_value = None;
                for shard in &shards {
                    if let Some(row) = shard.rows.first() {
                        let value = row.values.get(partial_index).cloned().unwrap_or(Value::Null);
                        if matches!(value, Value::Null) {
                            continue;
                        }
                        max_value = Some(match max_value {
                            Some(current) if compare_result_values(&current, &value).is_gt() => {
                                current
                            }
                            _ => value,
                        });
                    }
                }
                values.push(max_value.unwrap_or(Value::Null));
                partial_index += 1;
            }
        }
    }

    let columns = expressions
        .iter()
        .enumerate()
        .map(|(index, expression)| match expression {
            SelectExpr::Aggregate(aggregate) => db_types::ColumnSchema {
                name: aggregate.alias.clone().unwrap_or_else(|| format!("agg_{index}")),
                column_type: db_types::ColumnType::BigInt,
                nullable: true,
            },
            SelectExpr::Column { .. } => unreachable!(),
        })
        .collect();
    Ok(ResultSet { columns, rows: vec![db_types::Row { values }], affected_rows: 0 })
}

fn numeric_value(value: &Value) -> Result<i64> {
    match value {
        Value::Integer(value) => Ok(i64::from(*value)),
        Value::BigInt(value) => Ok(*value),
        Value::Null => Ok(0),
        _ => Err(DbError::query("aggregate shard result had unexpected type")),
    }
}

fn merge_aggregate_value(function: AggregateFunction, values: &[Value]) -> Result<Value> {
    Ok(match function {
        AggregateFunction::Count | AggregateFunction::Sum => Value::BigInt(
            values
                .iter()
                .map(|value| {
                    Ok(match value {
                        Value::Integer(value) => i64::from(*value),
                        Value::BigInt(value) => *value,
                        Value::Null => 0,
                        _ => {
                            return Err(DbError::query(
                                "aggregate shard result had unexpected type",
                            ));
                        }
                    })
                })
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .sum(),
        ),
        AggregateFunction::Min => {
            values.iter().cloned().min_by(compare_result_values).unwrap_or(Value::Null)
        }
        AggregateFunction::Max => {
            values.iter().cloned().max_by(compare_result_values).unwrap_or(Value::Null)
        }
        AggregateFunction::Avg => {
            return Err(DbError::query("distributed AVG fan-out is not supported yet"));
        }
    })
}
