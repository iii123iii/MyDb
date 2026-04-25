fn parse_column_reference(expr: &AstExpr) -> Option<ColumnRef> {
    match expr {
        AstExpr::Identifier(ident) => Some(ColumnRef { table: None, column: ident.value.clone() }),
        AstExpr::CompoundIdentifier(parts) => parts.split_last().map(|(column, rest)| ColumnRef {
            table: rest.last().map(|part| part.value.clone()),
            column: column.value.clone(),
        }),
        AstExpr::Nested(expr) => parse_column_reference(expr),
        _ => None,
    }
}

fn resolve_column_index_local(
    columns: &[WorkingColumn],
    column: &ColumnRef,
    context: &str,
) -> Result<usize> {
    crate::helpers::resolve_column_index(columns, column, context)
}

fn working_columns_for_table(definition: &TableDefinition) -> Vec<WorkingColumn> {
    definition
        .columns
        .iter()
        .cloned()
        .map(|schema| WorkingColumn {
            schema,
            table_name: definition.name.clone(),
            table_alias: None,
        })
        .collect()
}

fn wildcard_columns_local(working_set: &WorkingSet) -> Vec<ColumnSchema> {
    working_set
        .columns
        .iter()
        .map(|column| ColumnSchema {
            name: if working_set.multiple_sources {
                format!(
                    "{}.{}",
                    column.table_alias.as_deref().unwrap_or(&column.table_name),
                    column.schema.name
                )
            } else {
                column.schema.name.clone()
            },
            column_type: column.schema.column_type,
            nullable: column.schema.nullable,
        })
        .collect()
}

fn parse_ast_value(value: &sqlparser::ast::ValueWithSpan) -> Result<Value> {
    match &value.value {
        sqlparser::ast::Value::Null => Ok(Value::Null),
        sqlparser::ast::Value::Boolean(value) => Ok(Value::Boolean(*value)),
        sqlparser::ast::Value::SingleQuotedString(value)
        | sqlparser::ast::Value::DoubleQuotedString(value)
        | sqlparser::ast::Value::TripleSingleQuotedString(value)
        | sqlparser::ast::Value::TripleDoubleQuotedString(value)
        | sqlparser::ast::Value::EscapedStringLiteral(value)
        | sqlparser::ast::Value::UnicodeStringLiteral(value) => Ok(Value::Text(value.clone())),
        sqlparser::ast::Value::Number(value, _) => {
            if let Ok(value) = value.parse::<i32>() {
                return Ok(Value::Integer(value));
            }
            if let Ok(value) = value.parse::<i64>() {
                return Ok(Value::BigInt(value));
            }
            Err(DbError::query(format!("unsupported numeric literal '{value}'")))
        }
        sqlparser::ast::Value::Placeholder(name) => {
            let index =
                name.strip_prefix('$').unwrap_or(name).parse::<usize>().map_err(|_| {
                    DbError::invalid_input("invalid prepared statement placeholder")
                })?;
            Ok(Value::Parameter(index))
        }
        _ => Err(DbError::query(format!("unsupported literal '{value}'"))),
    }
}

fn ast_comparison_op(op: &AstBinaryOperator) -> Option<db_sql_parser::ComparisonOp> {
    Some(match op {
        AstBinaryOperator::Eq => db_sql_parser::ComparisonOp::Eq,
        AstBinaryOperator::NotEq => db_sql_parser::ComparisonOp::NotEq,
        AstBinaryOperator::Gt => db_sql_parser::ComparisonOp::Gt,
        AstBinaryOperator::GtEq => db_sql_parser::ComparisonOp::Gte,
        AstBinaryOperator::Lt => db_sql_parser::ComparisonOp::Lt,
        AstBinaryOperator::LtEq => db_sql_parser::ComparisonOp::Lte,
        _ => return None,
    })
}

fn eval_arithmetic(left: Value, right: Value, op: &AstBinaryOperator) -> Result<Value> {
    match (left, right, op) {
        (Value::Integer(left), Value::Integer(right), AstBinaryOperator::Plus) => {
            Ok(Value::Integer(left + right))
        }
        (Value::Integer(left), Value::Integer(right), AstBinaryOperator::Minus) => {
            Ok(Value::Integer(left - right))
        }
        (Value::Integer(left), Value::Integer(right), AstBinaryOperator::Multiply) => {
            Ok(Value::Integer(left * right))
        }
        (Value::Integer(left), Value::Integer(right), AstBinaryOperator::Divide) => {
            Ok(Value::Integer(left / right))
        }
        (Value::BigInt(left), Value::BigInt(right), AstBinaryOperator::Plus) => {
            Ok(Value::BigInt(left + right))
        }
        (Value::Text(left), Value::Text(right), AstBinaryOperator::StringConcat) => {
            Ok(Value::Text(format!("{left}{right}")))
        }
        _ => Err(DbError::query("unsupported expression operator")),
    }
}

fn function_args_local(arguments: FunctionArguments) -> Result<Vec<FunctionArgExpr>> {
    let FunctionArguments::List(arguments) = arguments else {
        return Err(DbError::query("unsupported function argument form"));
    };
    arguments
        .args
        .into_iter()
        .map(|arg| match arg {
            FunctionArg::Unnamed(arg) => Ok(arg),
            FunctionArg::Named { .. } | FunctionArg::ExprNamed { .. } => {
                Err(DbError::query("named function arguments are not supported"))
            }
        })
        .collect()
}

fn projection_has_ast_aggregates(items: &[SelectItem]) -> bool {
    items.iter().any(|item| match item {
        SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => {
            ast_expr_has_aggregate(expr)
        }
        _ => false,
    })
}

fn ast_expr_has_aggregate(expr: &AstExpr) -> bool {
    match expr {
        AstExpr::Function(function) => function
            .name
            .0
            .last()
            .and_then(|part| part.as_ident())
            .map(|ident| {
                matches!(
                    ident.value.to_ascii_lowercase().as_str(),
                    "count" | "sum" | "avg" | "min" | "max"
                )
            })
            .unwrap_or(false),
        AstExpr::BinaryOp { left, right, .. } => {
            ast_expr_has_aggregate(left) || ast_expr_has_aggregate(right)
        }
        AstExpr::Nested(expr) => ast_expr_has_aggregate(expr),
        _ => false,
    }
}

fn parse_ast_group_by(group_by: &sqlparser::ast::GroupByExpr) -> Result<Vec<AstExpr>> {
    match group_by {
        sqlparser::ast::GroupByExpr::Expressions(expressions, modifiers) => {
            if !modifiers.is_empty() {
                return Err(DbError::query("GROUP BY modifiers are not supported"));
            }
            Ok(expressions.clone())
        }
        sqlparser::ast::GroupByExpr::All(_) => Err(DbError::query("GROUP BY ALL is not supported")),
    }
}

fn value_type(value: &Value) -> ColumnType {
    match value {
        Value::SmallInt(_) => ColumnType::SmallInt,
        Value::Integer(_) => ColumnType::Integer,
        Value::BigInt(_) => ColumnType::BigInt,
        Value::Real(_) => ColumnType::Real,
        Value::Double(_) => ColumnType::Double,
        Value::Numeric(_) => ColumnType::Numeric,
        Value::Boolean(_) => ColumnType::Boolean,
        Value::Text(_) => ColumnType::Text,
        Value::Date(_) => ColumnType::Date,
        Value::Timestamp(_) => ColumnType::Timestamp,
        Value::Binary(_) => ColumnType::Binary,
        Value::Json(_) => ColumnType::Json,
        Value::Uuid(_) => ColumnType::Uuid,
        Value::Null | Value::Parameter(_) => ColumnType::Null,
    }
}

fn result_column_index(columns: &[ColumnSchema], column: &str) -> Result<usize> {
    columns
        .iter()
        .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
        .ok_or_else(|| DbError::invalid_input(format!("unknown ORDER BY column '{column}'")))
}

fn ast_usize(expr: AstExpr) -> Result<usize> {
    match expr {
        AstExpr::Value(value) => match parse_ast_value(&value)? {
            Value::Integer(value) if value >= 0 => Ok(value as usize),
            Value::BigInt(value) if value >= 0 => Ok(value as usize),
            _ => Err(DbError::query("LIMIT/OFFSET must be a non-negative integer")),
        },
        _ => Err(DbError::query("LIMIT/OFFSET must be a literal integer")),
    }
}

fn ast_limit_clause(
    limit: Option<sqlparser::ast::LimitClause>,
) -> Result<(Option<usize>, Option<usize>)> {
    match limit {
        None => Ok((None, None)),
        Some(sqlparser::ast::LimitClause::LimitOffset { limit, offset, limit_by }) => {
            if !limit_by.is_empty() {
                return Err(DbError::query("LIMIT BY is not supported"));
            }
            Ok((
                limit.map(ast_usize).transpose()?,
                offset.map(|offset| ast_usize(offset.value)).transpose()?,
            ))
        }
        Some(sqlparser::ast::LimitClause::OffsetCommaLimit { offset, limit }) => {
            Ok((Some(ast_usize(limit)?), Some(ast_usize(offset)?)))
        }
    }
}

fn set_operation(
    left: ResultSet,
    right: ResultSet,
    op: sqlparser::ast::SetOperator,
    quantifier: sqlparser::ast::SetQuantifier,
) -> Result<ResultSet> {
    if left.columns.len() != right.columns.len() {
        return Err(DbError::invalid_input("set operation column counts do not match"));
    }
    let all = matches!(quantifier, sqlparser::ast::SetQuantifier::All);
    let mut rows = match op {
        sqlparser::ast::SetOperator::Union if all => {
            let mut rows = left.rows;
            rows.extend(right.rows);
            rows
        }
        sqlparser::ast::SetOperator::Union => {
            let mut rows = left.rows;
            rows.extend(right.rows);
            dedup_rows(rows)
        }
        sqlparser::ast::SetOperator::Intersect => {
            left.rows.into_iter().filter(|row| right.rows.contains(row)).collect()
        }
        sqlparser::ast::SetOperator::Except => {
            left.rows.into_iter().filter(|row| !right.rows.contains(row)).collect()
        }
        _ => return Err(DbError::query("unsupported set operation")),
    };
    if !all {
        rows = dedup_rows(rows);
    }
    Ok(ResultSet { columns: left.columns, rows, affected_rows: 0 })
}

fn dedup_rows(rows: Vec<Row>) -> Vec<Row> {
    let mut unique = Vec::new();
    for row in rows {
        if !unique.contains(&row) {
            unique.push(row);
        }
    }
    unique
}

fn combine_rows(left: &Row, right: &Row) -> Row {
    let mut values = left.values.clone();
    values.extend(right.values.clone());
    Row { values }
}

fn compare_sort_values_local(
    left: &Value,
    right: &Value,
    nulls_first: Option<bool>,
) -> std::cmp::Ordering {
    match (left, right) {
        (Value::Null, Value::Null) => std::cmp::Ordering::Equal,
        (Value::Null, _) => {
            if nulls_first.unwrap_or(false) {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            }
        }
        (_, Value::Null) => {
            if nulls_first.unwrap_or(false) {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        }
        _ => compare_ordering_local(left, right).unwrap_or(std::cmp::Ordering::Equal),
    }
}

fn compare_ordering_local(left: &Value, right: &Value) -> Option<std::cmp::Ordering> {
    match (left, right) {
        (Value::Integer(left), Value::Integer(right)) => Some(left.cmp(right)),
        (Value::BigInt(left), Value::BigInt(right)) => Some(left.cmp(right)),
        (Value::Integer(left), Value::BigInt(right)) => Some(i64::from(*left).cmp(right)),
        (Value::BigInt(left), Value::Integer(right)) => Some(left.cmp(&i64::from(*right))),
        (Value::Text(left), Value::Text(right)) => Some(left.cmp(right)),
        (Value::Boolean(left), Value::Boolean(right)) => Some(left.cmp(right)),
        (Value::Null, Value::Null) => Some(std::cmp::Ordering::Equal),
        _ => None,
    }
}

fn table_factor_name_local(relation: &sqlparser::ast::TableFactor) -> Result<String> {
    match relation {
        sqlparser::ast::TableFactor::Table { name, .. } => Ok(name.to_string()),
        _ => Err(DbError::query("unsupported table reference")),
    }
}

fn assignment_column_name(target: &sqlparser::ast::AssignmentTarget) -> Result<String> {
    match target {
        sqlparser::ast::AssignmentTarget::ColumnName(object_name) => object_name
            .0
            .last()
            .and_then(|part| part.as_ident())
            .map(|ident| ident.value.clone())
            .ok_or_else(|| DbError::query("UPDATE assignment missing target column")),
        sqlparser::ast::AssignmentTarget::Tuple(_) => {
            Err(DbError::query("tuple UPDATE assignments are not supported"))
        }
    }
}

