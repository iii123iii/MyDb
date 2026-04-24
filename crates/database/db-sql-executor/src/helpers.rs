use std::cmp::Ordering;

use db_catalog::TableDefinition;
use db_common::{DbError, Result};
use db_index::BTreeIndex;
use db_sql_parser::{
    AggregateExpr, AggregateFunction, ColumnRef, ComparisonOp, FilterExpr, OrderByExpr, Projection,
    SelectExpr,
};
use db_types::{ColumnSchema, ColumnType, Row, Value};

#[derive(Debug, Clone)]
pub(crate) struct WorkingColumn {
    pub(crate) schema: ColumnSchema,
    pub(crate) table_name: String,
    pub(crate) table_alias: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct WorkingSet {
    pub(crate) columns: Vec<WorkingColumn>,
    pub(crate) rows: Vec<Row>,
    pub(crate) multiple_sources: bool,
}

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
    let mut mapped = vec![Value::Null; definition.columns.len()];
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

pub(crate) fn apply_offset_limit(rows: &mut Vec<Row>, offset: Option<usize>, limit: Option<usize>) {
    let offset = offset.unwrap_or(0);
    if offset >= rows.len() {
        rows.clear();
        return;
    }
    if offset > 0 {
        rows.drain(0..offset);
    }
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
}

pub(crate) fn apply_assignments(
    definition: &TableDefinition,
    mut row: Row,
    assignments: &[(String, Value)],
) -> Result<Row> {
    for (column, value) in assignments {
        let index = definition
            .columns
            .iter()
            .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
            .ok_or_else(|| DbError::invalid_input(format!("unknown update column '{column}'")))?;
        row.values[index] = value.clone();
    }
    validate_row_values(definition, &row.values)?;
    Ok(row)
}

pub(crate) fn projection_has_aggregates(projection: &Projection) -> bool {
    matches!(projection, Projection::Expressions(expressions) if expressions.iter().any(|expr| matches!(expr, SelectExpr::Aggregate(_))))
}

pub(crate) fn projection_has_non_aggregates(projection: &Projection) -> bool {
    match projection {
        Projection::Wildcard => true,
        Projection::Expressions(expressions) => {
            expressions.iter().any(|expr| matches!(expr, SelectExpr::Column { .. }))
        }
    }
}

pub(crate) fn apply_order_by(working_set: &mut WorkingSet, order_by: &[OrderByExpr]) -> Result<()> {
    if order_by.is_empty() {
        return Ok(());
    }
    let rules = order_by
        .iter()
        .map(|expr| {
            Ok((
                resolve_column_index(&working_set.columns, &expr.column, "ORDER BY")?,
                expr.asc,
                expr.nulls_first,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    working_set.rows.sort_by(|left, right| {
        for (index, asc, nulls_first) in &rules {
            let ordering =
                compare_sort_values(&left.values[*index], &right.values[*index], *nulls_first);
            let ordering = if *asc { ordering } else { ordering.reverse() };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });
    Ok(())
}

fn compare_sort_values(left: &Value, right: &Value, nulls_first: Option<bool>) -> Ordering {
    match (left, right) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => {
            if nulls_first.unwrap_or(false) {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (_, Value::Null) => {
            if nulls_first.unwrap_or(false) {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        _ => compare_ordering(left, right).unwrap_or(Ordering::Equal),
    }
}

pub(crate) fn resolve_join_column(
    columns: &[WorkingColumn],
    column: &ColumnRef,
    context: &str,
) -> Result<usize> {
    resolve_column_index(columns, column, context)
}

fn resolve_column_index(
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

pub(crate) fn rebuild_index(
    index: &BTreeIndex,
    rows: Vec<(u64, Row)>,
    column_index: usize,
) -> Result<()> {
    index.rebuild(rows.into_iter().filter_map(|(row_id, row)| {
        row.values.get(column_index).cloned().map(|value| (value, row_id))
    }))
}

pub(crate) fn row_matches_single_table(
    definition: &TableDefinition,
    row: &Row,
    filter: &FilterExpr,
) -> Result<bool> {
    let columns = definition
        .columns
        .iter()
        .cloned()
        .map(|schema| WorkingColumn {
            schema,
            table_name: definition.name.clone(),
            table_alias: None,
        })
        .collect::<Vec<_>>();
    row_matches(&columns, row, filter)
}

pub(crate) fn row_matches(
    columns: &[WorkingColumn],
    row: &Row,
    filter: &FilterExpr,
) -> Result<bool> {
    match filter {
        FilterExpr::Comparison { column, op, value } => {
            let index = resolve_column_index(columns, column, "filter")?;
            Ok(row.values.get(index).is_some_and(|candidate| compare_values(candidate, value, *op)))
        }
        FilterExpr::And(left, right) => {
            Ok(row_matches(columns, row, left)? && row_matches(columns, row, right)?)
        }
        FilterExpr::Or(left, right) => {
            Ok(row_matches(columns, row, left)? || row_matches(columns, row, right)?)
        }
    }
}

fn validate_row_values(definition: &TableDefinition, values: &[Value]) -> Result<()> {
    if values.len() != definition.columns.len() {
        return Err(DbError::invalid_input(format!(
            "table '{}' expects {} values but received {}",
            definition.name,
            definition.columns.len(),
            values.len()
        )));
    }

    for (column, value) in definition.columns.iter().zip(values.iter()) {
        if matches!(value, Value::Null) {
            if !column.nullable {
                return Err(DbError::invalid_input(format!(
                    "column '{}' cannot be null",
                    column.name
                )));
            }
            continue;
        }

        if !value_matches_column_type(value, column.column_type) {
            return Err(DbError::invalid_input(format!(
                "column '{}' expects {:?} but received {:?}",
                column.name, column.column_type, value
            )));
        }
    }

    Ok(())
}

fn value_matches_column_type(value: &Value, column_type: ColumnType) -> bool {
    matches!(
        (column_type, value),
        (ColumnType::SmallInt, Value::SmallInt(_))
            | (ColumnType::Integer, Value::SmallInt(_) | Value::Integer(_))
            | (ColumnType::BigInt, Value::SmallInt(_) | Value::Integer(_) | Value::BigInt(_))
            | (ColumnType::Real, Value::Real(_))
            | (ColumnType::Double, Value::Real(_) | Value::Double(_))
            | (ColumnType::Numeric, Value::Numeric(_))
            | (ColumnType::Boolean, Value::Boolean(_))
            | (ColumnType::Text, Value::Text(_))
            | (ColumnType::Date, Value::Date(_) | Value::Text(_))
            | (ColumnType::Timestamp, Value::Timestamp(_) | Value::Text(_))
            | (ColumnType::Binary, Value::Binary(_))
            | (ColumnType::Json, Value::Json(_) | Value::Text(_))
            | (ColumnType::Uuid, Value::Uuid(_) | Value::Text(_))
            | (ColumnType::Null, Value::Null)
    )
}

pub(crate) fn compare_values(left: &Value, right: &Value, op: ComparisonOp) -> bool {
    match compare_ordering(left, right) {
        Some(Ordering::Equal) => {
            matches!(op, ComparisonOp::Eq | ComparisonOp::Gte | ComparisonOp::Lte)
        }
        Some(Ordering::Greater) => {
            matches!(op, ComparisonOp::Gt | ComparisonOp::Gte | ComparisonOp::NotEq)
        }
        Some(Ordering::Less) => {
            matches!(op, ComparisonOp::Lt | ComparisonOp::Lte | ComparisonOp::NotEq)
        }
        None => matches!(op, ComparisonOp::NotEq) && left != right,
    }
}

fn compare_ordering(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::SmallInt(left), Value::SmallInt(right)) => Some(left.cmp(right)),
        (Value::SmallInt(left), Value::Integer(right)) => Some(i32::from(*left).cmp(right)),
        (Value::Integer(left), Value::SmallInt(right)) => Some(left.cmp(&i32::from(*right))),
        (Value::SmallInt(left), Value::BigInt(right)) => Some(i64::from(*left).cmp(right)),
        (Value::BigInt(left), Value::SmallInt(right)) => Some(left.cmp(&i64::from(*right))),
        (Value::Integer(left), Value::Integer(right)) => Some(left.cmp(right)),
        (Value::Integer(left), Value::BigInt(right)) => Some(i64::from(*left).cmp(right)),
        (Value::BigInt(left), Value::Integer(right)) => Some(left.cmp(&i64::from(*right))),
        (Value::BigInt(left), Value::BigInt(right)) => Some(left.cmp(right)),
        (Value::Real(left), Value::Real(right)) => left.partial_cmp(right),
        (Value::Double(left), Value::Double(right)) => left.partial_cmp(right),
        (Value::Real(left), Value::Double(right)) => f64::from(*left).partial_cmp(right),
        (Value::Double(left), Value::Real(right)) => left.partial_cmp(&f64::from(*right)),
        (Value::Numeric(left), Value::Numeric(right)) => Some(left.cmp(right)),
        (Value::Boolean(left), Value::Boolean(right)) => Some(left.cmp(right)),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        (Value::Date(left), Value::Date(right)) => Some(left.cmp(right)),
        (Value::Timestamp(left), Value::Timestamp(right)) => Some(left.cmp(right)),
        (Value::Binary(left), Value::Binary(right)) => Some(left.cmp(right)),
        (Value::Json(left), Value::Json(right)) => Some(left.cmp(right)),
        (Value::Uuid(left), Value::Uuid(right)) => Some(left.cmp(right)),
        (Value::Null, Value::Null) => Some(Ordering::Equal),
        _ => None,
    }
}
