impl SqlExecutor {
    fn execute_ast_query(
        &self,
        query: &sqlparser::ast::Query,
        txn: Transaction,
    ) -> Result<ResultSet> {
        self.execute_ast_query_with_ctes(query, txn, &HashMap::new())
    }

    fn execute_ast_query_with_ctes(
        &self,
        query: &sqlparser::ast::Query,
        txn: Transaction,
        outer_ctes: &HashMap<String, ResultSet>,
    ) -> Result<ResultSet> {
        let mut ctes = outer_ctes.clone();
        if let Some(with) = &query.with {
            if with.recursive {
                return Err(DbError::query("recursive CTEs are not supported"));
            }
            for cte in &with.cte_tables {
                let name = cte.alias.name.value.clone();
                let result = self.execute_ast_query_with_ctes(&cte.query, txn, &ctes)?;
                ctes.insert(name, result);
            }
        }
        let mut result = self.eval_set_expr(&query.body, txn, &ctes)?;
        if let Some(order_by) = &query.order_by {
            let OrderByKind::Expressions(expressions) = &order_by.kind else {
                return Err(DbError::query("unsupported ORDER BY clause"));
            };
            for expr in expressions.iter().rev() {
                let name = parse_column_reference(&expr.expr)
                    .ok_or_else(|| DbError::query("ORDER BY supports only result columns"))?;
                let index = result_column_index(&result.columns, &name.column)?;
                let asc = expr.options.asc.unwrap_or(true);
                let nulls_first = expr.options.nulls_first;
                result.rows.sort_by(|left, right| {
                    let ordering = compare_sort_values_local(
                        &left.values[index],
                        &right.values[index],
                        nulls_first,
                    );
                    if asc { ordering } else { ordering.reverse() }
                });
            }
        }
        let (limit, offset) = ast_limit_clause(query.limit_clause.clone())?;
        apply_offset_limit(&mut result.rows, offset, limit);
        Ok(result)
    }

    fn eval_set_expr(
        &self,
        set_expr: &SetExpr,
        txn: Transaction,
        ctes: &HashMap<String, ResultSet>,
    ) -> Result<ResultSet> {
        match set_expr {
            SetExpr::Select(select) => self.execute_ast_select(select, txn, ctes),
            SetExpr::Query(query) => self.execute_ast_query_with_ctes(query, txn, ctes),
            SetExpr::SetOperation { op, set_quantifier, left, right } => {
                let left = self.eval_set_expr(left, txn, ctes)?;
                let right = self.eval_set_expr(right, txn, ctes)?;
                set_operation(left, right, *op, *set_quantifier)
            }
            _ => Err(DbError::query("unsupported query expression")),
        }
    }
}
