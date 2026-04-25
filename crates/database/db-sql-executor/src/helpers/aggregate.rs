fn evaluate_aggregate(
    working_set: &WorkingSet,
    aggregate: &AggregateExpr,
) -> Result<(ColumnSchema, Value)> {
    match aggregate.function {
        AggregateFunction::Count => {
            let count = match &aggregate.column {
                Some(column) => {
                    let index = resolve_column_index(&working_set.columns, column, "aggregate")?;
                    working_set
                        .rows
                        .iter()
                        .filter(|row| !matches!(row.values[index], Value::Null))
                        .count() as i64
                }
                None => working_set.rows.len() as i64,
            };
            Ok((
                ColumnSchema {
                    name: aggregate_name(aggregate),
                    column_type: ColumnType::BigInt,
                    nullable: false,
                },
                Value::BigInt(count),
            ))
        }
        AggregateFunction::Sum => {
            let (index, _column) = resolve_aggregate_column(working_set, aggregate, "SUM")?;
            let mut total = 0_i64;
            let mut seen = false;
            for row in &working_set.rows {
                match row.values.get(index) {
                    Some(Value::Integer(value)) => {
                        total += i64::from(*value);
                        seen = true;
                    }
                    Some(Value::BigInt(value)) => {
                        total += *value;
                        seen = true;
                    }
                    Some(Value::Null) => {}
                    _ => {
                        return Err(DbError::invalid_input("SUM supports only INT/BIGINT columns"));
                    }
                }
            }
            Ok((
                ColumnSchema {
                    name: aggregate_name(aggregate),
                    column_type: ColumnType::BigInt,
                    nullable: true,
                },
                if seen { Value::BigInt(total) } else { Value::Null },
            ))
        }
        AggregateFunction::Avg => {
            let (index, _) = resolve_aggregate_column(working_set, aggregate, "AVG")?;
            let mut total = 0_i64;
            let mut count = 0_i64;
            for row in &working_set.rows {
                match row.values.get(index) {
                    Some(Value::Integer(value)) => {
                        total += i64::from(*value);
                        count += 1;
                    }
                    Some(Value::BigInt(value)) => {
                        total += *value;
                        count += 1;
                    }
                    Some(Value::Null) => {}
                    _ => {
                        return Err(DbError::invalid_input("AVG supports only INT/BIGINT columns"));
                    }
                }
            }
            Ok((
                ColumnSchema {
                    name: aggregate_name(aggregate),
                    column_type: ColumnType::BigInt,
                    nullable: true,
                },
                if count == 0 { Value::Null } else { Value::BigInt(total / count) },
            ))
        }
        AggregateFunction::Min | AggregateFunction::Max => {
            let (index, column) = resolve_aggregate_column(
                working_set,
                aggregate,
                if matches!(aggregate.function, AggregateFunction::Min) { "MIN" } else { "MAX" },
            )?;
            let mut best: Option<Value> = None;
            for row in &working_set.rows {
                let Some(candidate) = row.values.get(index) else {
                    continue;
                };
                if matches!(candidate, Value::Null) {
                    continue;
                }
                let should_replace = match &best {
                    Some(current) => match compare_ordering(candidate, current) {
                        Some(Ordering::Less) => {
                            matches!(aggregate.function, AggregateFunction::Min)
                        }
                        Some(Ordering::Greater) => {
                            matches!(aggregate.function, AggregateFunction::Max)
                        }
                        _ => false,
                    },
                    None => true,
                };
                if should_replace {
                    best = Some(candidate.clone());
                }
            }
            Ok((
                ColumnSchema {
                    name: aggregate_name(aggregate),
                    column_type: column.schema.column_type,
                    nullable: true,
                },
                best.unwrap_or(Value::Null),
            ))
        }
    }
}

fn evaluate_aggregate_schema(
    working_set: &WorkingSet,
    aggregate: &AggregateExpr,
) -> Result<ColumnSchema> {
    Ok(match aggregate.function {
        AggregateFunction::Count => ColumnSchema {
            name: aggregate_name(aggregate),
            column_type: ColumnType::BigInt,
            nullable: false,
        },
        AggregateFunction::Sum | AggregateFunction::Avg => ColumnSchema {
            name: aggregate_name(aggregate),
            column_type: ColumnType::BigInt,
            nullable: true,
        },
        AggregateFunction::Min | AggregateFunction::Max => {
            let (_, column) = resolve_aggregate_column(
                working_set,
                aggregate,
                if matches!(aggregate.function, AggregateFunction::Min) { "MIN" } else { "MAX" },
            )?;
            ColumnSchema {
                name: aggregate_name(aggregate),
                column_type: column.schema.column_type,
                nullable: true,
            }
        }
    })
}

fn aggregate_name(aggregate: &AggregateExpr) -> String {
    aggregate.alias.clone().unwrap_or_else(|| match (&aggregate.function, &aggregate.column) {
        (AggregateFunction::Count, None) => "COUNT(*)".to_string(),
        (function, Some(column)) => {
            format!("{:?}({})", function, column.column).to_ascii_uppercase()
        }
        (function, None) => format!("{:?}", function).to_ascii_uppercase(),
    })
}

fn resolve_aggregate_column<'a>(
    working_set: &'a WorkingSet,
    aggregate: &AggregateExpr,
    name: &str,
) -> Result<(usize, &'a WorkingColumn)> {
    let column = aggregate
        .column
        .as_ref()
        .ok_or_else(|| DbError::invalid_input(format!("{name} requires a column argument")))?;
    let index = resolve_column_index(&working_set.columns, column, "aggregate")?;
    Ok((index, &working_set.columns[index]))
}
