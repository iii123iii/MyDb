impl SqlExecutor {
    fn project_ast_rows(
        &self,
        working_set: &WorkingSet,
        projection: &[SelectItem],
        txn: Transaction,
    ) -> Result<(Vec<ColumnSchema>, Vec<Row>)> {
        if projection.len() == 1 && matches!(projection[0], SelectItem::Wildcard(_)) {
            return Ok((wildcard_columns_local(working_set), working_set.rows.clone()));
        }
        let columns = projection
            .iter()
            .map(|item| self.ast_projection_column(item, working_set, None, txn))
            .collect::<Result<Vec<_>>>()?;
        let rows = working_set
            .rows
            .iter()
            .map(|row| {
                let values = projection
                    .iter()
                    .map(|item| self.eval_ast_projection(item, working_set, row, txn, None))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Row { values })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((columns, rows))
    }

    fn project_ast_groups(
        &self,
        working_set: &WorkingSet,
        projection: &[SelectItem],
        group_exprs: &[AstExpr],
        having: Option<&AstExpr>,
        txn: Transaction,
    ) -> Result<(Vec<ColumnSchema>, Vec<Row>)> {
        let mut groups: Vec<(Vec<Value>, Vec<Row>)> = Vec::new();
        for row in &working_set.rows {
            let key = group_exprs
                .iter()
                .map(|expr| self.eval_ast_expr(expr, &working_set.columns, row, txn, None))
                .collect::<Result<Vec<_>>>()?;
            if let Some((_, rows)) = groups.iter_mut().find(|(candidate, _)| *candidate == key) {
                rows.push(row.clone());
            } else {
                groups.push((key, vec![row.clone()]));
            }
        }
        if groups.is_empty() && group_exprs.is_empty() {
            groups.push((Vec::new(), Vec::new()));
        }
        let columns = projection
            .iter()
            .map(|item| self.ast_projection_column(item, working_set, Some(&groups[0].1), txn))
            .collect::<Result<Vec<_>>>()?;
        let mut rows = Vec::new();
        for (_, group_rows) in groups {
            let sample = group_rows.first().cloned().unwrap_or(Row { values: Vec::new() });
            if let Some(having) = having
                && !self.eval_ast_bool(
                    having,
                    &working_set.columns,
                    &sample,
                    txn,
                    Some(&group_rows),
                )?
            {
                continue;
            }
            let values = projection
                .iter()
                .map(|item| {
                    self.eval_ast_projection(item, working_set, &sample, txn, Some(&group_rows))
                })
                .collect::<Result<Vec<_>>>()?;
            rows.push(Row { values });
        }
        Ok((columns, rows))
    }

    fn ast_projection_column(
        &self,
        item: &SelectItem,
        working_set: &WorkingSet,
        group_rows: Option<&[Row]>,
        txn: Transaction,
    ) -> Result<ColumnSchema> {
        match item {
            SelectItem::UnnamedExpr(expr) => {
                let value = working_set
                    .rows
                    .first()
                    .map(|row| self.eval_ast_expr(expr, &working_set.columns, row, txn, group_rows))
                    .transpose()?
                    .unwrap_or(Value::Null);
                Ok(ColumnSchema {
                    name: expr.to_string(),
                    column_type: value_type(&value),
                    nullable: true,
                })
            }
            SelectItem::ExprWithAlias { expr, alias } => {
                let mut column = self.ast_projection_column(
                    &SelectItem::UnnamedExpr(expr.clone()),
                    working_set,
                    group_rows,
                    txn,
                )?;
                column.name = alias.value.clone();
                Ok(column)
            }
            SelectItem::Wildcard(_) => {
                Err(DbError::query("wildcard mixed with expressions is not supported"))
            }
            _ => Err(DbError::query("unsupported projection item")),
        }
    }

    fn eval_ast_projection(
        &self,
        item: &SelectItem,
        working_set: &WorkingSet,
        row: &Row,
        txn: Transaction,
        group_rows: Option<&[Row]>,
    ) -> Result<Value> {
        match item {
            SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => {
                self.eval_ast_expr(expr, &working_set.columns, row, txn, group_rows)
            }
            _ => Err(DbError::query("unsupported projection item")),
        }
    }

    fn eval_ast_bool(
        &self,
        expr: &AstExpr,
        columns: &[WorkingColumn],
        row: &Row,
        txn: Transaction,
        group_rows: Option<&[Row]>,
    ) -> Result<bool> {
        Ok(match self.eval_ast_expr(expr, columns, row, txn, group_rows)? {
            Value::Boolean(value) => value,
            Value::Null => false,
            other => {
                return Err(DbError::invalid_input(format!("expected boolean, got {other:?}")));
            }
        })
    }

    fn eval_ast_expr(
        &self,
        expr: &AstExpr,
        columns: &[WorkingColumn],
        row: &Row,
        txn: Transaction,
        group_rows: Option<&[Row]>,
    ) -> Result<Value> {
        Ok(match expr {
            AstExpr::Value(value) => parse_ast_value(value)?,
            AstExpr::Identifier(_) | AstExpr::CompoundIdentifier(_) => {
                let column = parse_column_reference(expr)
                    .ok_or_else(|| DbError::invalid_input("invalid column reference"))?;
                row.values
                    .get(resolve_column_index_local(columns, &column, "expression")?)
                    .cloned()
                    .unwrap_or(Value::Null)
            }
            AstExpr::Nested(expr) => self.eval_ast_expr(expr, columns, row, txn, group_rows)?,
            AstExpr::IsNull(expr) => {
                let value = self.eval_ast_expr(expr, columns, row, txn, group_rows)?;
                Value::Boolean(matches!(value, Value::Null))
            }
            AstExpr::IsNotNull(expr) => {
                let value = self.eval_ast_expr(expr, columns, row, txn, group_rows)?;
                Value::Boolean(!matches!(value, Value::Null))
            }
            AstExpr::UnaryOp { op, expr } if op.to_string() == "-" => {
                match self.eval_ast_expr(expr, columns, row, txn, group_rows)? {
                    Value::Integer(value) => Value::Integer(-value),
                    Value::BigInt(value) => Value::BigInt(-value),
                    other => {
                        return Err(DbError::invalid_input(format!(
                            "cannot negate value {other:?}"
                        )));
                    }
                }
            }
            AstExpr::BinaryOp { left, op, right } => {
                if matches!(op, AstBinaryOperator::And | AstBinaryOperator::Or) {
                    let left = self.eval_ast_bool(left, columns, row, txn, group_rows)?;
                    let right = self.eval_ast_bool(right, columns, row, txn, group_rows)?;
                    Value::Boolean(if matches!(op, AstBinaryOperator::And) {
                        left && right
                    } else {
                        left || right
                    })
                } else if let Some(cmp) = ast_comparison_op(op) {
                    let left = self.eval_ast_expr(left, columns, row, txn, group_rows)?;
                    let right = self.eval_ast_expr(right, columns, row, txn, group_rows)?;
                    Value::Boolean(compare_values(&left, &right, cmp))
                } else {
                    let left = self.eval_ast_expr(left, columns, row, txn, group_rows)?;
                    let right = self.eval_ast_expr(right, columns, row, txn, group_rows)?;
                    eval_arithmetic(left, right, op)?
                }
            }
            AstExpr::Function(function) => {
                let name = function
                    .name
                    .0
                    .last()
                    .and_then(|part| part.as_ident())
                    .map(|ident| ident.value.to_ascii_lowercase())
                    .ok_or_else(|| DbError::query("function name is missing"))?;
                if let Some(rows) = group_rows
                    && matches!(name.as_str(), "count" | "sum" | "avg" | "min" | "max")
                {
                    return self.eval_ast_aggregate(
                        &name,
                        function.args.clone(),
                        columns,
                        rows,
                        txn,
                    );
                }
                let args = function_args_local(function.args.clone())?;
                match (name.as_str(), &args[..]) {
                    ("lower", [FunctionArgExpr::Expr(arg)]) => {
                        match self.eval_ast_expr(arg, columns, row, txn, group_rows)? {
                            Value::Text(value) => Value::Text(value.to_ascii_lowercase()),
                            Value::Null => Value::Null,
                            _ => return Err(DbError::invalid_input("lower() expects TEXT")),
                        }
                    }
                    _ => return Err(DbError::query(format!("unsupported function '{name}'"))),
                }
            }
            AstExpr::Subquery(query) => {
                let result = self.execute_ast_query(query, txn)?;
                match result.rows.as_slice() {
                    [] => Value::Null,
                    [row] if row.values.len() == 1 => row.values[0].clone(),
                    _ => {
                        return Err(DbError::invalid_input(
                            "scalar subquery returned multiple values",
                        ));
                    }
                }
            }
            AstExpr::InSubquery { expr, subquery, negated } => {
                let value = self.eval_ast_expr(expr, columns, row, txn, group_rows)?;
                let result = self.execute_ast_query(subquery, txn)?;
                let found = result
                    .rows
                    .iter()
                    .any(|candidate| candidate.values.first().is_some_and(|rhs| rhs == &value));
                Value::Boolean(if *negated { !found } else { found })
            }
            _ => return Err(DbError::query(format!("unsupported expression '{expr}'"))),
        })
    }

    fn eval_ast_aggregate(
        &self,
        name: &str,
        args: FunctionArguments,
        columns: &[WorkingColumn],
        rows: &[Row],
        txn: Transaction,
    ) -> Result<Value> {
        let args = function_args_local(args)?;
        if name == "count" && matches!(args.as_slice(), [FunctionArgExpr::Wildcard]) {
            return Ok(Value::BigInt(rows.len() as i64));
        }
        let [FunctionArgExpr::Expr(expr)] = &args[..] else {
            return Err(DbError::query("aggregate requires one expression argument"));
        };
        let values = rows
            .iter()
            .map(|row| self.eval_ast_expr(expr, columns, row, txn, None))
            .collect::<Result<Vec<_>>>()?;
        match name {
            "count" => Ok(Value::BigInt(
                values.iter().filter(|value| !matches!(value, Value::Null)).count() as i64,
            )),
            "sum" => {
                let mut total = 0_i64;
                let mut seen = false;
                for value in values {
                    match value {
                        Value::Integer(value) => {
                            total += i64::from(value);
                            seen = true;
                        }
                        Value::BigInt(value) => {
                            total += value;
                            seen = true;
                        }
                        Value::Null => {}
                        _ => return Err(DbError::invalid_input("SUM supports only INT/BIGINT")),
                    }
                }
                Ok(if seen { Value::BigInt(total) } else { Value::Null })
            }
            "avg" => {
                let mut total = 0_i64;
                let mut count = 0_i64;
                for value in values {
                    match value {
                        Value::Integer(value) => {
                            total += i64::from(value);
                            count += 1;
                        }
                        Value::BigInt(value) => {
                            total += value;
                            count += 1;
                        }
                        Value::Null => {}
                        _ => return Err(DbError::invalid_input("AVG supports only INT/BIGINT")),
                    }
                }
                Ok(if count == 0 { Value::Null } else { Value::BigInt(total / count) })
            }
            "min" | "max" => {
                let mut best: Option<Value> = None;
                for value in values.into_iter().filter(|value| !matches!(value, Value::Null)) {
                    let replace = match &best {
                        None => true,
                        Some(current) => match compare_ordering_local(&value, current) {
                            Some(std::cmp::Ordering::Less) => name == "min",
                            Some(std::cmp::Ordering::Greater) => name == "max",
                            _ => false,
                        },
                    };
                    if replace {
                        best = Some(value);
                    }
                }
                Ok(best.unwrap_or(Value::Null))
            }
            _ => Err(DbError::query("unsupported aggregate")),
        }
    }
}
