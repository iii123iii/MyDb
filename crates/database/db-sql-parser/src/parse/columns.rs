fn parse_limit(
    limit: Option<sqlparser::ast::LimitClause>,
) -> Result<(Option<usize>, Option<usize>)> {
    let Some(limit) = limit else {
        return Ok((None, None));
    };
    match limit {
        sqlparser::ast::LimitClause::LimitOffset { limit, offset, limit_by } => {
            if !limit_by.is_empty() {
                return Err(DbError::query("LIMIT BY is not supported"));
            }
            Ok((
                limit.map(parse_non_negative_usize).transpose()?,
                offset.map(|offset| parse_non_negative_usize(offset.value)).transpose()?,
            ))
        }
        sqlparser::ast::LimitClause::OffsetCommaLimit { offset, limit } => {
            Ok((Some(parse_non_negative_usize(limit)?), Some(parse_non_negative_usize(offset)?)))
        }
    }
}

fn parse_non_negative_usize(expr: AstExpr) -> Result<usize> {
    match parse_expr_as_value(expr)? {
        Value::Integer(value) if value >= 0 => Ok(value as usize),
        Value::BigInt(value) if value >= 0 => Ok(value as usize),
        _ => Err(DbError::query("LIMIT/OFFSET must be a non-negative integer")),
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ParsedColumn {
    schema: ColumnSchema,
    default_value: Option<Value>,
    primary_key: bool,
}

fn parse_column(column: sqlparser::ast::ColumnDef) -> Result<ParsedColumn> {
    let mut nullable = true;
    let mut default_value = None;
    let mut primary_key = false;
    for option in column.options {
        match option.option {
            ColumnOption::Null => nullable = true,
            ColumnOption::NotNull => nullable = false,
            ColumnOption::Default(expr) => default_value = Some(parse_expr_as_value(expr)?),
            ColumnOption::PrimaryKey(_) => {
                nullable = false;
                primary_key = true;
            }
            _ => return Err(DbError::query("unsupported column option")),
        }
    }
    Ok(ParsedColumn {
        schema: ColumnSchema {
            name: column.name.value,
            column_type: parse_column_type(&column.data_type)?,
            nullable,
        },
        default_value,
        primary_key,
    })
}

fn parse_column_type(data_type: &DataType) -> Result<ColumnType> {
    match data_type {
        DataType::SmallInt(_) => Ok(ColumnType::SmallInt),
        DataType::Int(_) | DataType::Integer(_) => Ok(ColumnType::Integer),
        DataType::BigInt(_) => Ok(ColumnType::BigInt),
        DataType::Float(_) | DataType::Real => Ok(ColumnType::Real),
        DataType::Double(_) | DataType::DoublePrecision => Ok(ColumnType::Double),
        DataType::Decimal(_) | DataType::Numeric(_) => Ok(ColumnType::Numeric),
        DataType::Bool | DataType::Boolean => Ok(ColumnType::Boolean),
        DataType::Text | DataType::String(_) | DataType::Varchar(_) | DataType::Char(_) => {
            Ok(ColumnType::Text)
        }
        DataType::Date => Ok(ColumnType::Date),
        DataType::Timestamp(_, _) | DataType::TimestampNtz(_) => Ok(ColumnType::Timestamp),
        DataType::Binary(_) | DataType::Varbinary(_) | DataType::Blob(_) | DataType::Bytea => {
            Ok(ColumnType::Binary)
        }
        DataType::JSON | DataType::JSONB => Ok(ColumnType::Json),
        DataType::Uuid => Ok(ColumnType::Uuid),
        _ => Err(DbError::query(format!("unsupported column type '{data_type}'"))),
    }
}
