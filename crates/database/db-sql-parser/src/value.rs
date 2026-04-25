fn parse_expr_as_value(expr: AstExpr) -> Result<Value> {
    match expr {
        AstExpr::Value(value) => parse_value(value),
        AstExpr::UnaryOp { op, expr } if op.to_string() == "-" => match parse_expr_as_value(*expr)?
        {
            Value::Integer(value) => Ok(Value::Integer(-value)),
            Value::BigInt(value) => Ok(Value::BigInt(-value)),
            _ => Err(DbError::query("unsupported negative literal")),
        },
        AstExpr::Nested(expr) => parse_expr_as_value(*expr),
        _ => Err(DbError::query("expected a literal value")),
    }
}

fn parse_value(value: ValueWithSpan) -> Result<Value> {
    match value.value {
        SqlValue::Placeholder(name) => parse_placeholder(&name),
        SqlValue::Null => Ok(Value::Null),
        SqlValue::Boolean(value) => Ok(Value::Boolean(value)),
        SqlValue::SingleQuotedString(value)
        | SqlValue::DoubleQuotedString(value)
        | SqlValue::TripleSingleQuotedString(value)
        | SqlValue::TripleDoubleQuotedString(value)
        | SqlValue::EscapedStringLiteral(value)
        | SqlValue::UnicodeStringLiteral(value) => Ok(Value::Text(value)),
        SqlValue::Number(value, _) => {
            if let Ok(value) = value.parse::<i32>() {
                return Ok(Value::Integer(value));
            }
            if let Ok(value) = value.parse::<i64>() {
                return Ok(Value::BigInt(value));
            }
            Err(DbError::query(format!("unsupported numeric literal '{value}'")))
        }
        _ => Err(DbError::query(format!("unsupported literal '{value}'"))),
    }
}

fn parse_placeholder(name: &str) -> Result<Value> {
    let index = name
        .strip_prefix('$')
        .ok_or_else(|| DbError::query(format!("unsupported placeholder '{name}'")))?
        .parse::<usize>()
        .map_err(|_| DbError::query(format!("unsupported placeholder '{name}'")))?;
    if index == 0 {
        return Err(DbError::query("placeholder indexes start at 1"));
    }
    Ok(Value::Parameter(index))
}
