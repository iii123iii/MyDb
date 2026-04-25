impl SqlExecutor {
    fn execute_select(&self, plan: SelectPlan, txn: Transaction) -> Result<ResultSet> {
        let mut working_set = self.materialize_source(&plan.source, txn)?;
        if let Some(filter) = plan.filter.as_ref() {
            working_set.rows = working_set
                .rows
                .into_iter()
                .filter_map(|row| match row_matches(&working_set.columns, &row, filter) {
                    Ok(true) => Some(Ok(row)),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<Vec<_>>>()?;
        }

        let has_aggregates = projection_has_aggregates(&plan.projection);
        if plan.group_by.is_empty()
            && has_aggregates
            && projection_has_non_aggregates(&plan.projection)
        {
            return Err(DbError::invalid_input(
                "mixing aggregate and non-aggregate projections is not supported",
            ));
        }

        if plan.group_by.is_empty() && !has_aggregates {
            apply_order_by(&mut working_set, &plan.order_by)?;
        }

        let (columns, mut rows) = if !plan.group_by.is_empty() {
            project_grouped_aggregates(&working_set, &plan.projection, &plan.group_by)?
        } else if has_aggregates {
            project_aggregates(&working_set, &plan.projection)?
        } else {
            project_rows(&working_set, &plan.projection)?
        };

        if (!plan.group_by.is_empty() || has_aggregates) && !plan.order_by.is_empty() {
            let mut projected = WorkingSet {
                columns: columns
                    .iter()
                    .cloned()
                    .map(|schema| WorkingColumn {
                        schema,
                        table_name: String::new(),
                        table_alias: None,
                    })
                    .collect(),
                rows,
                multiple_sources: false,
            };
            apply_order_by(&mut projected, &plan.order_by)?;
            rows = projected.rows;
        }

        apply_offset_limit(&mut rows, plan.offset, plan.limit);
        Ok(ResultSet { columns, rows, affected_rows: 0 })
    }

    fn materialize_source(&self, source: &PlannedSource, txn: Transaction) -> Result<WorkingSet> {
        match source {
            PlannedSource::Table { table, access, residual_filter } => {
                self.materialize_table(table, txn, access, residual_filter.as_ref())
            }
            PlannedSource::NestedLoopJoin { left, right, on, .. } => {
                self.materialize_join(left, right, on, txn)
            }
            PlannedSource::IndexNestedLoopJoin {
                outer,
                inner,
                inner_index,
                on,
                inner_first,
                ..
            } => self.materialize_index_join(outer, inner, inner_index, on, *inner_first, txn),
            PlannedSource::HashJoin { left, right, on, build_left, .. } => {
                self.materialize_hash_join(left, right, on, *build_left, txn)
            }
            PlannedSource::SortMergeJoin { left, right, on, .. } => {
                self.materialize_sort_merge_join(left, right, on, txn)
            }
        }
    }

    fn materialize_table(
        &self,
        table: &TableRef,
        txn: Transaction,
        access: &TableAccess,
        residual_filter: Option<&FilterExpr>,
    ) -> Result<WorkingSet> {
        let definition = self.catalog.get_table(&table.name)?;
        let rows = self
            .plan_rows(&definition, txn, access, residual_filter)?
            .into_iter()
            .map(|(_, row)| row)
            .collect();
        Ok(WorkingSet {
            columns: definition
                .columns
                .into_iter()
                .map(|schema| WorkingColumn {
                    schema,
                    table_name: table.name.clone(),
                    table_alias: table.alias.clone(),
                })
                .collect(),
            rows,
            multiple_sources: false,
        })
    }

    fn materialize_join(
        &self,
        left: &PlannedTable,
        right: &PlannedTable,
        on: &db_sql_parser::JoinCondition,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let left_definition = self.catalog.get_table(&left.table.name)?;
        let right_definition = self.catalog.get_table(&right.table.name)?;
        let left_rows = self
            .plan_rows(&left_definition, txn, &left.access, left.residual_filter.as_ref())?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();
        let right_rows = self
            .plan_rows(&right_definition, txn, &right.access, right.residual_filter.as_ref())?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();

        let left_columns = left_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: left.table.name.clone(),
                table_alias: left.table.alias.clone(),
            })
            .collect::<Vec<_>>();
        let right_columns = right_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: right.table.name.clone(),
                table_alias: right.table.alias.clone(),
            })
            .collect::<Vec<_>>();
        let join_indices = resolve_join_indices(&left_columns, &right_columns, on)?;

        let mut rows = Vec::new();
        for left_row in &left_rows {
            for right_row in &right_rows {
                if rows_match_join_keys(left_row, right_row, &join_indices) {
                    let mut values = left_row.values.clone();
                    values.extend(right_row.values.clone());
                    rows.push(Row { values });
                }
            }
        }

        let mut columns = left_columns;
        columns.extend(right_columns);
        Ok(WorkingSet { columns, rows, multiple_sources: true })
    }

    fn materialize_index_join(
        &self,
        outer: &PlannedTable,
        inner: &PlannedTable,
        inner_index: &str,
        on: &db_sql_parser::JoinCondition,
        inner_first: bool,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let outer_definition = self.catalog.get_table(&outer.table.name)?;
        let inner_definition = self.catalog.get_table(&inner.table.name)?;
        let outer_rows =
            self.plan_rows(&outer_definition, txn, &outer.access, outer.residual_filter.as_ref())?;

        let outer_columns = outer_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: outer.table.name.clone(),
                table_alias: outer.table.alias.clone(),
            })
            .collect::<Vec<_>>();
        let inner_columns = inner_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: inner.table.name.clone(),
                table_alias: inner.table.alias.clone(),
            })
            .collect::<Vec<_>>();
        let join_indices = resolve_join_indices(&outer_columns, &inner_columns, on)?;
        let Some((outer_index, _)) = join_indices.first().copied() else {
            return Err(DbError::query("JOIN requires at least one equality key"));
        };
        let index = self.lookup_index(inner_index)?.ok_or_else(|| {
            DbError::invalid_state(format!("planned index '{inner_index}' is not loaded"))
        })?;

        let mut rows = Vec::new();
        for (_, outer_row) in &outer_rows {
            let Some(value) = outer_row.values.get(outer_index) else {
                continue;
            };
            for (_, inner_row) in self.rowstore.scan_txn_by_row_ids(
                &inner_definition,
                txn,
                Some(&self.transactions),
                &index.lookup_eq(value)?,
            )? {
                if let Some(filter) = inner.residual_filter.as_ref()
                    && !row_matches_single_table(&inner_definition, &inner_row, filter)?
                {
                    continue;
                }
                if rows_match_join_keys(outer_row, &inner_row, &join_indices) {
                    let mut values = if inner_first {
                        inner_row.values.clone()
                    } else {
                        outer_row.values.clone()
                    };
                    if inner_first {
                        values.extend(outer_row.values.clone());
                    } else {
                        values.extend(inner_row.values.clone());
                    }
                    rows.push(Row { values });
                }
            }
        }

        let mut columns;
        if inner_first {
            columns = inner_columns;
            columns.extend(outer_columns);
        } else {
            columns = outer_columns;
            columns.extend(inner_columns);
        }
        Ok(WorkingSet { columns, rows, multiple_sources: true })
    }

    fn materialize_hash_join(
        &self,
        left: &PlannedTable,
        right: &PlannedTable,
        on: &db_sql_parser::JoinCondition,
        build_left: bool,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let left_definition = self.catalog.get_table(&left.table.name)?;
        let right_definition = self.catalog.get_table(&right.table.name)?;
        let left_rows = self
            .plan_rows(&left_definition, txn, &left.access, left.residual_filter.as_ref())?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();
        let right_rows = self
            .plan_rows(&right_definition, txn, &right.access, right.residual_filter.as_ref())?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();

        let left_columns = table_working_columns(&left_definition, &left.table);
        let right_columns = table_working_columns(&right_definition, &right.table);
        let join_indices = resolve_join_indices(&left_columns, &right_columns, on)?;
        let mut rows = Vec::new();

        if build_left {
            let mut hash: HashMap<String, Vec<&Row>> = HashMap::new();
            for row in &left_rows {
                hash.entry(join_key(row, &join_indices, true)).or_default().push(row);
            }
            for right_row in &right_rows {
                if let Some(left_matches) = hash.get(&join_key(right_row, &join_indices, false)) {
                    for left_row in left_matches {
                        if rows_match_join_keys(left_row, right_row, &join_indices) {
                            let mut values = left_row.values.clone();
                            values.extend(right_row.values.clone());
                            rows.push(Row { values });
                        }
                    }
                }
            }
        } else {
            let mut hash: HashMap<String, Vec<&Row>> = HashMap::new();
            for row in &right_rows {
                hash.entry(join_key(row, &join_indices, false)).or_default().push(row);
            }
            for left_row in &left_rows {
                if let Some(right_matches) = hash.get(&join_key(left_row, &join_indices, true)) {
                    for right_row in right_matches {
                        if rows_match_join_keys(left_row, right_row, &join_indices) {
                            let mut values = left_row.values.clone();
                            values.extend(right_row.values.clone());
                            rows.push(Row { values });
                        }
                    }
                }
            }
        }

        let mut columns = left_columns;
        columns.extend(right_columns);
        Ok(WorkingSet { columns, rows, multiple_sources: true })
    }

    fn materialize_sort_merge_join(
        &self,
        left: &PlannedTable,
        right: &PlannedTable,
        on: &db_sql_parser::JoinCondition,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let mut set = self.materialize_join(left, right, on, txn)?;
        let key_count = on.keys.len();
        set.rows.sort_by(|left, right| {
            for index in 0..key_count {
                let ordering =
                    compare_sort_values_local(&left.values[index], &right.values[index], None);
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }
            }
            std::cmp::Ordering::Equal
        });
        Ok(set)
    }

    fn plan_rows(
        &self,
        definition: &TableDefinition,
        txn: Transaction,
        access: &TableAccess,
        residual_filter: Option<&FilterExpr>,
    ) -> Result<Vec<(u64, Row)>> {
        let candidate_rows = match access {
            TableAccess::Empty => Vec::new(),
            TableAccess::FullScan { .. } => {
                self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?
            }
            TableAccess::IndexEq { index, value, .. } => match self.lookup_index(index)? {
                Some(index) => self.rowstore.scan_txn_by_row_ids(
                    definition,
                    txn,
                    Some(&self.transactions),
                    &index.lookup_eq(value)?,
                )?,
                None => self.rowstore.scan_txn_with_row_ids(
                    definition,
                    txn,
                    Some(&self.transactions),
                )?,
            },
            TableAccess::IndexRange { index, lower, upper, .. } => {
                match self.lookup_index(index)? {
                    Some(index) => {
                        let row_ids = index.lookup_range(
                            lower.as_ref().map(index_bound),
                            upper.as_ref().map(index_bound),
                        )?;
                        self.rowstore.scan_txn_by_row_ids(
                            definition,
                            txn,
                            Some(&self.transactions),
                            &row_ids,
                        )?
                    }
                    None => self.rowstore.scan_txn_with_row_ids(
                        definition,
                        txn,
                        Some(&self.transactions),
                    )?,
                }
            }
            TableAccess::IndexOnly { index, value, lower, upper, .. } => {
                match self.lookup_index(index)? {
                    Some(index) => {
                        let row_ids = if let Some(value) = value {
                            index.lookup_eq(value)?
                        } else {
                            index.lookup_range(
                                lower.as_ref().map(index_bound),
                                upper.as_ref().map(index_bound),
                            )?
                        };
                        self.rowstore.scan_txn_by_row_ids(
                            definition,
                            txn,
                            Some(&self.transactions),
                            &row_ids,
                        )?
                    }
                    None => self.rowstore.scan_txn_with_row_ids(
                        definition,
                        txn,
                        Some(&self.transactions),
                    )?,
                }
            }
        };

        Ok(match residual_filter {
            Some(filter) => candidate_rows
                .into_iter()
                .filter_map(|(row_id, row)| {
                    match row_matches_single_table(definition, &row, filter) {
                        Ok(true) => Some(Ok((row_id, row))),
                        Ok(false) => None,
                        Err(error) => Some(Err(error)),
                    }
                })
                .collect::<Result<Vec<_>>>()?,
            None => candidate_rows,
        })
    }

}
