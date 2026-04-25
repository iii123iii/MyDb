fn build_partial_aggregate_sql(
    source: &SelectSource,
    projection: &Projection,
    filter: Option<&FilterExpr>,
) -> Result<String> {
    let Projection::Expressions(expressions) = projection else {
        return Err(DbError::query("aggregate fan-out requires explicit projection"));
    };
    let mut parts = Vec::new();
    for (index, expression) in expressions.iter().enumerate() {
        let SelectExpr::Aggregate(aggregate) = expression else {
            return Err(DbError::query(
                "distributed aggregate fan-out requires aggregate-only projection",
            ));
        };
        match aggregate.function {
            AggregateFunction::Avg => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("AVG requires a column"))?;
                let column_sql = render_column_ref(column);
                parts.push(format!("COUNT({column_sql}) AS __avg_count_{index}"));
                parts.push(format!("SUM({column_sql}) AS __avg_sum_{index}"));
            }
            AggregateFunction::Count => {
                let expr = aggregate
                    .column
                    .as_ref()
                    .map(render_column_ref)
                    .unwrap_or_else(|| "*".to_string());
                parts.push(format!("COUNT({expr}) AS __agg_{index}"));
            }
            AggregateFunction::Sum => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("SUM requires a column"))?;
                parts.push(format!("SUM({}) AS __agg_{index}", render_column_ref(column)));
            }
            AggregateFunction::Min => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("MIN requires a column"))?;
                parts.push(format!("MIN({}) AS __agg_{index}", render_column_ref(column)));
            }
            AggregateFunction::Max => {
                let column = aggregate
                    .column
                    .as_ref()
                    .ok_or_else(|| DbError::query("MAX requires a column"))?;
                parts.push(format!("MAX({}) AS __agg_{index}", render_column_ref(column)));
            }
        }
    }

    let mut sql = format!("SELECT {} FROM {}", parts.join(", "), render_select_source(source));
    if let Some(filter) = filter {
        sql.push_str(" WHERE ");
        sql.push_str(&render_filter_expr(filter));
    }
    sql.push(';');
    Ok(sql)
}

fn render_select_source(source: &SelectSource) -> String {
    match source {
        SelectSource::Table(table) => render_table_ref(table),
        SelectSource::InnerJoin { left, right, on } => {
            let predicates = on
                .keys
                .iter()
                .map(|key| {
                    format!("{} = {}", render_column_ref(&key.left), render_column_ref(&key.right))
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            format!(
                "{} INNER JOIN {} ON {}",
                render_table_ref(left),
                render_table_ref(right),
                predicates
            )
        }
    }
}

fn render_table_ref(table: &db_sql_parser::TableRef) -> String {
    match &table.alias {
        Some(alias) => format!("{} AS {alias}", table.name),
        None => table.name.clone(),
    }
}

fn render_column_ref(column: &db_sql_parser::ColumnRef) -> String {
    match &column.table {
        Some(table) => format!("{table}.{}", column.column),
        None => column.column.clone(),
    }
}

fn render_filter_expr(filter: &FilterExpr) -> String {
    match filter {
        FilterExpr::Comparison { column, op, value } => {
            format!(
                "{} {} {}",
                render_column_ref(column),
                render_comparison_op(*op),
                render_literal(value)
            )
        }
        FilterExpr::IsNull { column, negated } => {
            format!("{} IS {}NULL", render_column_ref(column), if *negated { "NOT " } else { "" })
        }
        FilterExpr::And(left, right) => {
            format!("({} AND {})", render_filter_expr(left), render_filter_expr(right))
        }
        FilterExpr::Or(left, right) => {
            format!("({} OR {})", render_filter_expr(left), render_filter_expr(right))
        }
    }
}

fn render_comparison_op(op: ComparisonOp) -> &'static str {
    match op {
        ComparisonOp::Eq => "=",
        ComparisonOp::NotEq => "!=",
        ComparisonOp::Gt => ">",
        ComparisonOp::Gte => ">=",
        ComparisonOp::Lt => "<",
        ComparisonOp::Lte => "<=",
    }
}

fn render_literal(value: &Value) -> String {
    match value {
        Value::Parameter(index) => format!("${index}"),
        Value::Null => "NULL".to_string(),
        Value::SmallInt(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::Double(value) => value.to_string(),
        Value::Numeric(value) => value.clone(),
        Value::Date(value) | Value::Timestamp(value) | Value::Json(value) | Value::Uuid(value) => {
            format!("'{}'", value.replace('\'', "''"))
        }
        Value::Binary(value) => format!("'{value:?}'"),
        Value::Boolean(value) => value.to_string(),
        Value::Text(value) => format!("'{}'", value.replace('\'', "''")),
    }
}
