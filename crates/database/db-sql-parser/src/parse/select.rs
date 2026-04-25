fn parse_select(query: sqlparser::ast::Query) -> Result<Statement> {
    if query.with.is_some() {
        return Err(DbError::query("WITH queries require the advanced SELECT executor"));
    }
    let select = match *query.body {
        SetExpr::Select(select) => select,
        _ => return Err(DbError::query("only simple SELECT statements are supported")),
    };
    if select.from.len() != 1 {
        return Err(DbError::query("SELECT supports exactly one FROM item"));
    }
    if select.distinct.is_some() {
        return Err(DbError::query("SELECT DISTINCT is not supported"));
    }
    if select.having.is_some() {
        return Err(DbError::query("HAVING is not supported"));
    }

    let from = &select.from[0];
    if from.joins.len() > 1 {
        return Err(DbError::query("multi-join SELECT requires the advanced SELECT executor"));
    }
    let source = parse_select_source(&from.relation, &from.joins)?;
    let projection = parse_projection(&select.projection)?;
    let filter = select.selection.map(parse_filter_expr).transpose()?;
    let group_by = parse_group_by(select.group_by)?;
    let order_by = parse_order_by(query.order_by)?;
    let (limit, offset) = parse_limit(query.limit_clause)?;
    Ok(Statement::Select {
        source: Box::new(source),
        projection,
        filter,
        group_by,
        order_by,
        limit,
        offset,
    })
}

fn parse_group_by(group_by: sqlparser::ast::GroupByExpr) -> Result<Vec<ColumnRef>> {
    match group_by {
        sqlparser::ast::GroupByExpr::Expressions(expressions, modifiers) => {
            if !modifiers.is_empty() {
                return Err(DbError::query("GROUP BY modifiers are not supported"));
            }
            expressions
                .into_iter()
                .map(|expr| {
                    parse_column_reference(&expr)
                        .ok_or_else(|| DbError::query("GROUP BY supports only column references"))
                })
                .collect()
        }
        sqlparser::ast::GroupByExpr::All(_) => Err(DbError::query("GROUP BY ALL is not supported")),
    }
}

fn parse_select_source(
    relation: &TableFactor,
    joins: &[sqlparser::ast::Join],
) -> Result<SelectSource> {
    let left = parse_table_ref(relation)?;
    if joins.is_empty() {
        return Ok(SelectSource::Table(left));
    }

    let join = &joins[0];
    let constraint = match &join.join_operator {
        JoinOperator::Join(constraint) | JoinOperator::Inner(constraint) => constraint,
        _ => return Err(DbError::query("non-inner joins require the advanced SELECT executor")),
    };

    let JoinConstraint::On(expr) = constraint else {
        return Err(DbError::query("JOIN requires an ON column equality condition"));
    };

    Ok(SelectSource::InnerJoin {
        left,
        right: parse_table_ref(&join.relation)?,
        on: parse_join_condition(expr.clone())?,
    })
}

fn parse_join_condition(expr: AstExpr) -> Result<JoinCondition> {
    let mut keys = Vec::new();
    parse_join_condition_keys(expr, &mut keys)?;
    if keys.is_empty() {
        return Err(DbError::query("JOIN ON requires a column equality condition"));
    }
    Ok(JoinCondition { keys })
}

fn parse_join_condition_keys(expr: AstExpr, keys: &mut Vec<JoinKeyPair>) -> Result<()> {
    match expr {
        AstExpr::BinaryOp { left, op: SqlBinaryOperator::And, right } => {
            parse_join_condition_keys(*left, keys)?;
            parse_join_condition_keys(*right, keys)
        }
        AstExpr::BinaryOp { left, op: SqlBinaryOperator::Eq, right } => {
            let left = parse_column_reference(&left)
                .ok_or_else(|| DbError::query("JOIN ON requires a column equality condition"))?;
            let right = parse_column_reference(&right)
                .ok_or_else(|| DbError::query("JOIN ON requires a column equality condition"))?;
            keys.push(JoinKeyPair { left, right });
            Ok(())
        }
        AstExpr::Nested(expr) => parse_join_condition_keys(*expr, keys),
        _ => Err(DbError::query("JOIN ON requires a column equality condition")),
    }
}

fn parse_table_ref(relation: &TableFactor) -> Result<TableRef> {
    match relation {
        TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            version,
            with_ordinality,
            partitions,
            json_path,
            sample,
            index_hints,
        } => {
            if args.is_some()
                || !with_hints.is_empty()
                || version.is_some()
                || *with_ordinality
                || !partitions.is_empty()
                || json_path.is_some()
                || sample.is_some()
                || !index_hints.is_empty()
            {
                return Err(DbError::query("unsupported table reference"));
            }
            Ok(TableRef {
                name: name.to_string(),
                alias: alias.as_ref().map(|alias| alias.name.value.clone()),
            })
        }
        _ => Err(DbError::query("unsupported table reference")),
    }
}

fn parse_update(update: sqlparser::ast::Update) -> Result<Statement> {
    if !update.table.joins.is_empty() {
        return Err(DbError::query("UPDATE JOIN is not supported"));
    }
    if update.from.is_some() {
        return Err(DbError::query("advanced UPDATE forms are not supported"));
    }
    if update.returning.is_some()
        || update.limit.is_some()
        || update
            .assignments
            .iter()
            .any(|assignment| parse_expr_as_value(assignment.value.clone()).is_err())
    {
        return Ok(Statement::AdvancedUpdate(Box::new(update)));
    }
    let table = table_factor_name(&update.table.relation)?;
    let assignments = update
        .assignments
        .into_iter()
        .map(|assignment| {
            let column = match assignment.target {
                sqlparser::ast::AssignmentTarget::ColumnName(object_name) => object_name
                    .0
                    .last()
                    .and_then(|part| part.as_ident())
                    .map(|ident| ident.value.clone())
                    .ok_or_else(|| DbError::query("UPDATE assignment missing target column"))?,
                sqlparser::ast::AssignmentTarget::Tuple(_) => {
                    return Err(DbError::query("tuple UPDATE assignments are not supported"));
                }
            };
            Ok((column, parse_expr_as_value(assignment.value)?))
        })
        .collect::<Result<Vec<_>>>()?;
    if assignments.is_empty() {
        return Err(DbError::query("UPDATE requires at least one assignment"));
    }
    let filter = update.selection.map(parse_filter_expr).transpose()?;
    Ok(Statement::Update { table, assignments, filter })
}

fn parse_delete(delete: sqlparser::ast::Delete) -> Result<Statement> {
    if delete.using.is_some() {
        return Err(DbError::query("DELETE USING is not supported"));
    }
    if !delete.tables.is_empty() {
        return Err(DbError::query("multi-table DELETE is not supported"));
    }
    if !delete.order_by.is_empty() || delete.limit.is_some() || delete.returning.is_some() {
        return Ok(Statement::AdvancedDelete(Box::new(delete)));
    }

    let table = delete.from.to_string().trim_start_matches("FROM ").trim().to_string();
    if table.is_empty() {
        return Err(DbError::query("DELETE requires a table name"));
    }

    let filter = delete.selection.map(parse_filter_expr).transpose()?;
    Ok(Statement::Delete { table, filter })
}

fn parse_projection(items: &[SelectItem]) -> Result<Projection> {
    if items.len() == 1 && matches!(items[0], SelectItem::Wildcard(_)) {
        return Ok(Projection::Wildcard);
    }

    let expressions = items
        .iter()
        .map(|item| match item {
            SelectItem::UnnamedExpr(expr) => parse_select_expr(expr.clone(), None),
            SelectItem::ExprWithAlias { expr, alias } => {
                parse_select_expr(expr.clone(), Some(alias.value.clone()))
            }
            _ => Err(DbError::query("unsupported SELECT projection item")),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Projection::Expressions(expressions))
}

fn parse_select_expr(expr: AstExpr, alias: Option<String>) -> Result<SelectExpr> {
    if let Some(column) = parse_column_reference(&expr) {
        return Ok(SelectExpr::Column { column, alias });
    }
    if let AstExpr::Function(function) = expr {
        return Ok(SelectExpr::Aggregate(parse_aggregate_expr(function, alias)?));
    }
    Err(DbError::query("unsupported SELECT projection expression"))
}

fn parse_aggregate_expr(
    function_call: sqlparser::ast::Function,
    alias: Option<String>,
) -> Result<AggregateExpr> {
    if function_call.uses_odbc_syntax
        || !matches!(function_call.parameters, FunctionArguments::None)
        || function_call.filter.is_some()
        || function_call.null_treatment.is_some()
        || function_call.over.is_some()
        || !function_call.within_group.is_empty()
    {
        return Err(DbError::query("unsupported aggregate expression"));
    }

    let name = function_call
        .name
        .0
        .last()
        .and_then(|part| part.as_ident())
        .map(|ident| ident.value.to_ascii_uppercase())
        .ok_or_else(|| DbError::query("aggregate function name is missing"))?;
    let function = match name.as_str() {
        "COUNT" => AggregateFunction::Count,
        "SUM" => AggregateFunction::Sum,
        "AVG" => AggregateFunction::Avg,
        "MIN" => AggregateFunction::Min,
        "MAX" => AggregateFunction::Max,
        _ => return Err(DbError::query("unsupported aggregate function")),
    };

    let args = match &function_args(function_call.args)?[..] {
        [FunctionArgExpr::Wildcard] if matches!(function, AggregateFunction::Count) => None,
        [FunctionArgExpr::Expr(expr)] => Some(
            parse_column_reference(expr)
                .ok_or_else(|| DbError::query("aggregate functions require a column argument"))?,
        ),
        _ => return Err(DbError::query("unsupported aggregate arguments")),
    };
    if args.is_none() && !matches!(function, AggregateFunction::Count) {
        return Err(DbError::query("only COUNT supports wildcard arguments"));
    }

    Ok(AggregateExpr { function, column: args, alias })
}

fn function_args(arguments: FunctionArguments) -> Result<Vec<FunctionArgExpr>> {
    let FunctionArguments::List(arguments) = arguments else {
        return Err(DbError::query("unsupported function argument form"));
    };
    if arguments.duplicate_treatment.is_some() || !arguments.clauses.is_empty() {
        return Err(DbError::query("unsupported function argument form"));
    }
    arguments
        .args
        .into_iter()
        .map(|arg| match arg {
            FunctionArg::Unnamed(arg) => Ok(arg),
            _ => Err(DbError::query("unsupported function argument form")),
        })
        .collect()
}

fn parse_order_by(order_by: Option<sqlparser::ast::OrderBy>) -> Result<Vec<OrderByExpr>> {
    let Some(order_by) = order_by else {
        return Ok(Vec::new());
    };
    if order_by.interpolate.is_some() {
        return Err(DbError::query("unsupported ORDER BY clause"));
    }
    let OrderByKind::Expressions(expressions) = order_by.kind else {
        return Err(DbError::query("unsupported ORDER BY clause"));
    };
    expressions
        .into_iter()
        .map(|expr| {
            if expr.with_fill.is_some() {
                return Err(DbError::query("unsupported ORDER BY clause"));
            }
            let column = parse_column_reference(&expr.expr)
                .ok_or_else(|| DbError::query("ORDER BY supports only column references"))?;
            Ok(OrderByExpr {
                column,
                asc: expr.options.asc.unwrap_or(true),
                nulls_first: expr.options.nulls_first,
            })
        })
        .collect()
}
