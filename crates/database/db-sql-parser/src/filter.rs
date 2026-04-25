fn parse_filter_expr(expr: AstExpr) -> Result<FilterExpr> {
    match expr {
        AstExpr::IsNull(expr) => parse_null_predicate(*expr, false),
        AstExpr::IsNotNull(expr) => parse_null_predicate(*expr, true),
        AstExpr::BinaryOp { left, op, right } => match op {
            SqlBinaryOperator::And => Ok(FilterExpr::And(
                Box::new(parse_filter_expr(*left)?),
                Box::new(parse_filter_expr(*right)?),
            )),
            SqlBinaryOperator::Or => Ok(FilterExpr::Or(
                Box::new(parse_filter_expr(*left)?),
                Box::new(parse_filter_expr(*right)?),
            )),
            _ => parse_comparison(*left, op, *right),
        },
        AstExpr::Nested(expr) => parse_filter_expr(*expr),
        _ => Err(DbError::query("unsupported WHERE expression")),
    }
}

fn parse_null_predicate(expr: AstExpr, negated: bool) -> Result<FilterExpr> {
    let column = parse_column_reference(&expr)
        .ok_or_else(|| DbError::query("IS NULL requires a column reference"))?;
    Ok(FilterExpr::IsNull { column, negated })
}

fn parse_comparison(left: AstExpr, op: SqlBinaryOperator, right: AstExpr) -> Result<FilterExpr> {
    let op = match op {
        SqlBinaryOperator::Eq => ComparisonOp::Eq,
        SqlBinaryOperator::NotEq => ComparisonOp::NotEq,
        SqlBinaryOperator::Gt => ComparisonOp::Gt,
        SqlBinaryOperator::GtEq => ComparisonOp::Gte,
        SqlBinaryOperator::Lt => ComparisonOp::Lt,
        SqlBinaryOperator::LtEq => ComparisonOp::Lte,
        _ => return Err(DbError::query("unsupported WHERE comparison operator")),
    };

    if let Some(column) = parse_column_reference(&left) {
        return Ok(FilterExpr::Comparison { column, op, value: parse_expr_as_value(right)? });
    }
    if let Some(column) = parse_column_reference(&right) {
        return Ok(FilterExpr::Comparison {
            column,
            op: reverse_comparison(op),
            value: parse_expr_as_value(left)?,
        });
    }

    Err(DbError::query("WHERE comparisons must compare a column to a literal"))
}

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

fn reverse_comparison(op: ComparisonOp) -> ComparisonOp {
    match op {
        ComparisonOp::Eq => ComparisonOp::Eq,
        ComparisonOp::NotEq => ComparisonOp::NotEq,
        ComparisonOp::Gt => ComparisonOp::Lt,
        ComparisonOp::Gte => ComparisonOp::Lte,
        ComparisonOp::Lt => ComparisonOp::Gt,
        ComparisonOp::Lte => ComparisonOp::Gte,
    }
}
