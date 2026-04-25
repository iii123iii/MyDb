impl SqlExecutor {
    fn execute_ast_select(
        &self,
        select: &sqlparser::ast::Select,
        txn: Transaction,
        ctes: &HashMap<String, ResultSet>,
    ) -> Result<ResultSet> {
        if select.from.len() != 1 {
            return Err(DbError::query("advanced SELECT supports one FROM item"));
        }
        let mut working_set = self.ast_from_item(&select.from[0], txn, ctes)?;
        if let Some(filter) = &select.selection {
            let columns = working_set.columns.clone();
            working_set.rows = working_set
                .rows
                .into_iter()
                .filter_map(|row| match self.eval_ast_bool(filter, &columns, &row, txn, None) {
                    Ok(true) => Some(Ok(row)),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<Vec<_>>>()?;
        }

        let group_exprs = parse_ast_group_by(&select.group_by)?;
        let grouped = !group_exprs.is_empty() || projection_has_ast_aggregates(&select.projection);
        let (columns, rows) = if grouped {
            self.project_ast_groups(
                &working_set,
                &select.projection,
                &group_exprs,
                select.having.as_ref(),
                txn,
            )?
        } else {
            self.project_ast_rows(&working_set, &select.projection, txn)?
        };
        let rows = if select.distinct.is_some() { dedup_rows(rows) } else { rows };
        Ok(ResultSet { columns, rows, affected_rows: 0 })
    }

    fn ast_from_item(
        &self,
        item: &sqlparser::ast::TableWithJoins,
        txn: Transaction,
        ctes: &HashMap<String, ResultSet>,
    ) -> Result<WorkingSet> {
        let mut working_set = self.ast_table_factor(&item.relation, txn, ctes)?;
        for join in &item.joins {
            let right = self.ast_table_factor(&join.relation, txn, ctes)?;
            working_set = self.apply_ast_join(working_set, right, &join.join_operator, txn)?;
        }
        Ok(working_set)
    }

    fn apply_ast_join(
        &self,
        left: WorkingSet,
        right: WorkingSet,
        operator: &JoinOperator,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        match operator {
            JoinOperator::Join(constraint) | JoinOperator::Inner(constraint) => {
                self.nested_ast_join(left, right, Some(constraint), AstJoinKind::Inner, txn)
            }
            JoinOperator::Left(constraint) | JoinOperator::LeftOuter(constraint) => {
                self.nested_ast_join(left, right, Some(constraint), AstJoinKind::Left, txn)
            }
            JoinOperator::Right(constraint) | JoinOperator::RightOuter(constraint) => {
                self.nested_ast_join(left, right, Some(constraint), AstJoinKind::Right, txn)
            }
            JoinOperator::FullOuter(constraint) => {
                self.nested_ast_join(left, right, Some(constraint), AstJoinKind::Full, txn)
            }
            JoinOperator::CrossJoin(constraint) => {
                if !matches!(constraint, JoinConstraint::None) {
                    return Err(DbError::query("CROSS JOIN does not support an ON clause"));
                }
                self.nested_ast_join(left, right, None, AstJoinKind::Cross, txn)
            }
            _ => Err(DbError::query("unsupported JOIN type")),
        }
    }

    fn nested_ast_join(
        &self,
        left: WorkingSet,
        right: WorkingSet,
        constraint: Option<&JoinConstraint>,
        kind: AstJoinKind,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let mut columns = left.columns.clone();
        columns.extend(right.columns.clone());
        let left_width = left.columns.len();
        let right_width = right.columns.len();
        let null_left = Row { values: vec![Value::Null; left_width] };
        let null_right = Row { values: vec![Value::Null; right_width] };
        let mut matched_right = vec![false; right.rows.len()];
        let mut rows = Vec::new();

        for left_row in &left.rows {
            let mut matched_left = false;
            for (right_index, right_row) in right.rows.iter().enumerate() {
                let combined = combine_rows(left_row, right_row);
                if self.ast_join_matches(constraint, &columns, &combined, txn)? {
                    matched_left = true;
                    matched_right[right_index] = true;
                    rows.push(combined);
                }
            }
            if !matched_left && matches!(kind, AstJoinKind::Left | AstJoinKind::Full) {
                rows.push(combine_rows(left_row, &null_right));
            }
        }

        if matches!(kind, AstJoinKind::Right | AstJoinKind::Full) {
            for (right_index, right_row) in right.rows.iter().enumerate() {
                if !matched_right[right_index] {
                    rows.push(combine_rows(&null_left, right_row));
                }
            }
        }

        Ok(WorkingSet { columns, rows, multiple_sources: true })
    }

    fn ast_join_matches(
        &self,
        constraint: Option<&JoinConstraint>,
        columns: &[WorkingColumn],
        row: &Row,
        txn: Transaction,
    ) -> Result<bool> {
        match constraint {
            None | Some(JoinConstraint::None) => Ok(true),
            Some(JoinConstraint::On(expr)) => self.eval_ast_bool(expr, columns, row, txn, None),
            Some(JoinConstraint::Using(_)) | Some(JoinConstraint::Natural) => {
                Err(DbError::query("JOIN USING/NATURAL is not supported"))
            }
        }
    }

    fn ast_table_factor(
        &self,
        factor: &sqlparser::ast::TableFactor,
        txn: Transaction,
        ctes: &HashMap<String, ResultSet>,
    ) -> Result<WorkingSet> {
        match factor {
            sqlparser::ast::TableFactor::Table { name, alias, .. } => {
                let table_name = name.to_string();
                if let Some(result) = ctes.get(&table_name) {
                    return Ok(WorkingSet {
                        columns: result
                            .columns
                            .iter()
                            .cloned()
                            .map(|schema| WorkingColumn {
                                schema,
                                table_name: table_name.clone(),
                                table_alias: alias.as_ref().map(|alias| alias.name.value.clone()),
                            })
                            .collect(),
                        rows: result.rows.clone(),
                        multiple_sources: false,
                    });
                }
                let table = TableRef {
                    name: table_name.clone(),
                    alias: alias.as_ref().map(|alias| alias.name.value.clone()),
                };
                self.materialize_table(
                    &table,
                    txn,
                    &TableAccess::FullScan {
                        table: table_name,
                        estimate: db_planner::PlanEstimate::new(0, 0.0),
                    },
                    None,
                )
            }
            sqlparser::ast::TableFactor::Derived { subquery, alias, .. } => {
                let result = self.execute_ast_query_with_ctes(subquery, txn, ctes)?;
                let table_name = alias
                    .as_ref()
                    .map(|alias| alias.name.value.clone())
                    .unwrap_or_else(|| "subquery".to_string());
                Ok(WorkingSet {
                    columns: result
                        .columns
                        .iter()
                        .cloned()
                        .map(|schema| WorkingColumn {
                            schema,
                            table_name: table_name.clone(),
                            table_alias: None,
                        })
                        .collect(),
                    rows: result.rows,
                    multiple_sources: false,
                })
            }
            _ => Err(DbError::query("unsupported table reference")),
        }
    }
}
