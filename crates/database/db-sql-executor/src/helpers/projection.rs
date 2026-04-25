pub(crate) fn project_rows(
    working_set: &WorkingSet,
    projection: &Projection,
) -> Result<(Vec<ColumnSchema>, Vec<Row>)> {
    match projection {
        Projection::Wildcard => Ok((wildcard_columns(working_set), working_set.rows.clone())),
        Projection::Expressions(expressions) => {
            let mut indices = Vec::with_capacity(expressions.len());
            let mut columns = Vec::with_capacity(expressions.len());
            for expression in expressions {
                let SelectExpr::Column { column, alias } = expression else {
                    return Err(DbError::invalid_input(
                        "aggregate projection requires aggregate evaluation",
                    ));
                };
                let index = resolve_column_index(&working_set.columns, column, "projection")?;
                let base = &working_set.columns[index].schema;
                columns.push(ColumnSchema {
                    name: alias.clone().unwrap_or_else(|| base.name.clone()),
                    column_type: base.column_type,
                    nullable: base.nullable,
                });
                indices.push(index);
            }
            let rows = working_set
                .rows
                .iter()
                .map(|row| Row {
                    values: indices.iter().map(|index| row.values[*index].clone()).collect(),
                })
                .collect();
            Ok((columns, rows))
        }
    }
}

fn wildcard_columns(working_set: &WorkingSet) -> Vec<ColumnSchema> {
    working_set
        .columns
        .iter()
        .map(|column| ColumnSchema {
            name: if working_set.multiple_sources {
                format!("{}.{}", source_label(column), column.schema.name)
            } else {
                column.schema.name.clone()
            },
            column_type: column.schema.column_type,
            nullable: column.schema.nullable,
        })
        .collect()
}

pub(crate) fn project_aggregates(
    working_set: &WorkingSet,
    projection: &Projection,
) -> Result<(Vec<ColumnSchema>, Vec<Row>)> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::invalid_input("wildcard aggregate projection is not supported"));
    };
    let mut columns = Vec::with_capacity(expressions.len());
    let mut values = Vec::with_capacity(expressions.len());
    for expression in expressions {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::invalid_input(
                "mixing aggregate and non-aggregate projections is not supported",
            ));
        };
        let (column, value) = evaluate_aggregate(working_set, aggregate)?;
        columns.push(column);
        values.push(value);
    }
    Ok((columns, vec![Row { values }]))
}

pub(crate) fn project_grouped_aggregates(
    working_set: &WorkingSet,
    projection: &Projection,
    group_by: &[ColumnRef],
) -> Result<(Vec<ColumnSchema>, Vec<Row>)> {
    let group_indices = group_by
        .iter()
        .map(|column| resolve_column_index(&working_set.columns, column, "GROUP BY"))
        .collect::<Result<Vec<_>>>()?;

    if matches!(projection, Projection::Wildcard) {
        let ungrouped_column = working_set
            .columns
            .iter()
            .enumerate()
            .find(|(index, _)| !group_indices.contains(index));
        if let Some((_, column)) = ungrouped_column {
            return Err(DbError::invalid_input(format!(
                "wildcard projection with GROUP BY requires column '{}' to appear in GROUP BY",
                column.schema.name
            )));
        }

        let mut groups: Vec<(Vec<Value>, Row)> = Vec::new();
        for row in &working_set.rows {
            let key =
                group_indices.iter().map(|index| row.values[*index].clone()).collect::<Vec<_>>();
            if !groups.iter().any(|(candidate, _)| *candidate == key) {
                groups.push((key, row.clone()));
            }
        }
        return Ok((
            wildcard_columns(working_set),
            groups.into_iter().map(|(_, row)| row).collect(),
        ));
    }

    let Projection::Expressions(expressions) = projection else {
        unreachable!("wildcard projection was handled before expression projection")
    };

    let mut output_columns = Vec::with_capacity(expressions.len());
    for expression in expressions {
        match expression {
            SelectExpr::Column { column, alias } => {
                let index = resolve_column_index(&working_set.columns, column, "projection")?;
                if !group_indices.contains(&index) {
                    return Err(DbError::invalid_input(format!(
                        "projection column '{}' must appear in GROUP BY or be aggregated",
                        column.column
                    )));
                }
                let base = &working_set.columns[index].schema;
                output_columns.push(ColumnSchema {
                    name: alias.clone().unwrap_or_else(|| base.name.clone()),
                    column_type: base.column_type,
                    nullable: base.nullable,
                });
            }
            SelectExpr::Aggregate(aggregate) => {
                output_columns.push(evaluate_aggregate_schema(working_set, aggregate)?);
            }
        }
    }

    let mut groups: Vec<(Vec<Value>, Vec<Row>)> = Vec::new();
    for row in &working_set.rows {
        let key = group_indices.iter().map(|index| row.values[*index].clone()).collect::<Vec<_>>();
        if let Some((_, rows)) = groups.iter_mut().find(|(candidate, _)| *candidate == key) {
            rows.push(row.clone());
        } else {
            groups.push((key, vec![row.clone()]));
        }
    }

    let mut rows = Vec::with_capacity(groups.len());
    for (_, group_rows) in groups {
        let group_set = WorkingSet {
            columns: working_set.columns.clone(),
            rows: group_rows,
            multiple_sources: working_set.multiple_sources,
        };
        let mut values = Vec::with_capacity(expressions.len());
        for expression in expressions {
            match expression {
                SelectExpr::Column { column, .. } => {
                    let index = resolve_column_index(&group_set.columns, column, "projection")?;
                    values.push(group_set.rows[0].values[index].clone());
                }
                SelectExpr::Aggregate(aggregate) => {
                    values.push(evaluate_aggregate(&group_set, aggregate)?.1);
                }
            }
        }
        rows.push(Row { values });
    }
    Ok((output_columns, rows))
}
