impl QueryPlanner {
    pub fn new(catalog: Catalog) -> Self {
        Self { catalog }
    }

    pub fn plan(&self, statement: Statement) -> Result<PhysicalPlan> {
        Ok(match statement {
            Statement::CreateTable { name, columns, column_defaults, primary_key } => {
                PhysicalPlan::CreateTable { name, columns, column_defaults, primary_key }
            }
            Statement::CreateIndex { name, table, column, keys, unique } => {
                PhysicalPlan::CreateIndex { name, table, column, keys, unique }
            }
            Statement::DropTable { name, if_exists } => PhysicalPlan::DropTable { name, if_exists },
            Statement::AlterTableAddColumn { table, column, default_value } => {
                PhysicalPlan::AlterTableAddColumn { table, column, default_value }
            }
            Statement::AlterTableDropColumn { table, column, if_exists } => {
                PhysicalPlan::AlterTableDropColumn { table, column, if_exists }
            }
            Statement::AlterTableRenameColumn { table, old_column, new_column } => {
                PhysicalPlan::AlterTableRenameColumn { table, old_column, new_column }
            }
            Statement::Insert { table, columns, values } => {
                PhysicalPlan::Insert { table, columns, values }
            }
            Statement::InsertRows { table, columns, rows } => {
                PhysicalPlan::InsertRows { table, columns, rows }
            }
            Statement::Select { source, projection, filter, group_by, order_by, limit, offset } => {
                let source = self.plan_source(*source, filter.as_ref(), &projection, &order_by)?;
                PhysicalPlan::Select {
                    source: Box::new(source),
                    projection,
                    filter,
                    group_by,
                    order_by,
                    limit,
                    offset,
                }
            }
            Statement::Update { table, assignments, filter } => {
                let (access, residual_filter) =
                    self.plan_table_access(&table, filter, None, &[], &[])?;
                PhysicalPlan::Update { table, assignments, access, residual_filter }
            }
            Statement::Delete { table, filter } => {
                let (access, residual_filter) =
                    self.plan_table_access(&table, filter, None, &[], &[])?;
                PhysicalPlan::Delete { table, access, residual_filter }
            }
            Statement::Analyze { table } => PhysicalPlan::Analyze { table },
            Statement::Begin => PhysicalPlan::Begin,
            Statement::Commit => PhysicalPlan::Commit,
            Statement::Rollback => PhysicalPlan::Rollback,
            Statement::Explain { analyze, query_plan, statement } => {
                let plan = self.plan(*statement)?;
                PhysicalPlan::Explain { analyze, query_plan, plan: Box::new(plan) }
            }
            Statement::ShowTables => PhysicalPlan::ShowTables,
            Statement::ShowSchema { table } => PhysicalPlan::ShowSchema { table },
            Statement::ShowIndexes { table } => PhysicalPlan::ShowIndexes { table },
            Statement::Checkpoint => PhysicalPlan::Checkpoint,
            Statement::Vacuum => PhysicalPlan::Vacuum,
            Statement::BackupStart { path } => PhysicalPlan::BackupStart { path },
            Statement::BackupStatus => PhysicalPlan::BackupStatus,
            Statement::BackupFinish => PhysicalPlan::BackupFinish,
            Statement::ShowStorageStatus => PhysicalPlan::ShowStorageStatus,
            Statement::ShowReplicationStatus => PhysicalPlan::ShowReplicationStatus,
            Statement::ShowCompatibility => PhysicalPlan::ShowCompatibility,
            Statement::AdvancedQuery(query) => PhysicalPlan::AdvancedQuery(query),
            Statement::AdvancedInsert(insert) => PhysicalPlan::AdvancedInsert(insert),
            Statement::AdvancedUpdate(update) => PhysicalPlan::AdvancedUpdate(update),
            Statement::AdvancedDelete(delete) => PhysicalPlan::AdvancedDelete(delete),
        })
    }

    fn plan_source(
        &self,
        source: SelectSource,
        filter: Option<&FilterExpr>,
        projection: &Projection,
        order_by: &[OrderByExpr],
    ) -> Result<PlannedSource> {
        match source {
            SelectSource::Table(table) => {
                let projected_columns = projection_column_vec(projection);
                let (access, residual_filter) = self.plan_table_access(
                    &table.name,
                    filter.cloned(),
                    Some(&table),
                    &projected_columns,
                    order_by,
                )?;
                Ok(PlannedSource::Table { table, access, residual_filter })
            }
            SelectSource::InnerJoin { left, right, on } => {
                let left_filter = filter.and_then(|filter| filter_for_table(filter, &left));
                let right_filter = filter.and_then(|filter| filter_for_table(filter, &right));
                let left_access =
                    self.plan_table_access(&left.name, left_filter, None, &[], &[])?;
                let left_plan = PlannedTable {
                    table: left.clone(),
                    access: left_access.0,
                    residual_filter: left_access.1,
                };
                let right_access =
                    self.plan_table_access(&right.name, right_filter, None, &[], &[])?;
                let right_plan = PlannedTable {
                    table: right.clone(),
                    access: right_access.0,
                    residual_filter: right_access.1,
                };

                let left_rows = access_estimate(&left_plan.access).rows.max(1);
                let right_rows = access_estimate(&right_plan.access).rows.max(1);
                let estimate =
                    PlanEstimate::new(left_rows.min(right_rows), (left_rows + right_rows) as f64);
                if join_ordered_by_index(&self.catalog, &left, &right, &on)? {
                    return Ok(PlannedSource::SortMergeJoin {
                        left: left_plan,
                        right: right_plan,
                        on,
                        estimate,
                    });
                }
                if let Some(index) = join_index(&self.catalog, &right, &on.keys)? {
                    return Ok(PlannedSource::IndexNestedLoopJoin {
                        outer: left_plan,
                        inner: right_plan,
                        inner_index: index.name,
                        on,
                        inner_first: false,
                        estimate,
                    });
                }
                let reversed = reverse_join_condition(&on);
                if let Some(index) = join_index(&self.catalog, &left, &reversed.keys)? {
                    return Ok(PlannedSource::IndexNestedLoopJoin {
                        outer: right_plan,
                        inner: left_plan,
                        inner_index: index.name,
                        on: reversed,
                        inner_first: true,
                        estimate,
                    });
                }
                if left_rows + right_rows > 64 {
                    return Ok(PlannedSource::HashJoin {
                        left: left_plan,
                        right: right_plan,
                        on,
                        build_left: left_rows <= right_rows,
                        estimate,
                    });
                }
                Ok(PlannedSource::NestedLoopJoin {
                    left: left_plan,
                    right: right_plan,
                    on,
                    estimate,
                })
            }
        }
    }

    fn plan_table_access(
        &self,
        table: &str,
        filter: Option<FilterExpr>,
        table_ref: Option<&TableRef>,
        projected_columns: &[ColumnRef],
        order_by: &[OrderByExpr],
    ) -> Result<(TableAccess, Option<FilterExpr>)> {
        let table_rows = self.catalog.table_row_count(table)?.unwrap_or(1_000).max(1);
        let full_scan = TableAccess::FullScan {
            table: table.to_string(),
            estimate: PlanEstimate::new(table_rows, table_rows as f64),
        };
        let Some(filter) = filter else {
            return Ok((full_scan, None));
        };
        if has_null_equality(&filter) {
            return Ok((TableAccess::Empty, None));
        }

        let mut candidates = vec![(full_scan, Some(filter.clone()))];
        if let Some((index, value, residual)) = self.equality_access(table, &filter)? {
            let rows = estimate_eq_rows(&self.catalog, table_rows, &index);
            let estimate = PlanEstimate::new(rows, 4.0 + rows as f64);
            let mut access = TableAccess::IndexEq {
                table: table.to_string(),
                index: index.name.clone(),
                value: value.clone(),
                estimate,
            };
            if index_covers(table_ref, &index, projected_columns, order_by) {
                access = TableAccess::IndexOnly {
                    table: table.to_string(),
                    index: index.name,
                    value: Some(value),
                    lower: None,
                    upper: None,
                    columns: projected_columns.iter().map(|column| column.column.clone()).collect(),
                    estimate: PlanEstimate::new(rows, 2.0 + rows as f64 * 0.25),
                };
            }
            candidates.push((access, residual));
        }

        if let Some((index, lower, upper, residual)) = self.range_access(table, &filter)? {
            let rows = (table_rows / 4).max(1);
            let estimate = PlanEstimate::new(rows, 8.0 + rows as f64);
            let mut access = TableAccess::IndexRange {
                table: table.to_string(),
                index: index.name.clone(),
                lower: lower.clone(),
                upper: upper.clone(),
                estimate,
            };
            if index_covers(table_ref, &index, projected_columns, order_by) {
                access = TableAccess::IndexOnly {
                    table: table.to_string(),
                    index: index.name,
                    value: None,
                    lower,
                    upper,
                    columns: projected_columns.iter().map(|column| column.column.clone()).collect(),
                    estimate: PlanEstimate::new(rows, 4.0 + rows as f64 * 0.25),
                };
            }
            candidates.push((access, residual));
        }

        candidates.sort_by(|(left, _), (right, _)| {
            access_estimate(left)
                .cost
                .partial_cmp(&access_estimate(right).cost)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(candidates.remove(0))
    }

    fn equality_access(
        &self,
        table: &str,
        filter: &FilterExpr,
    ) -> Result<Option<(IndexDefinition, Value, Option<FilterExpr>)>> {
        let table_rows = self.catalog.table_row_count(table)?.unwrap_or(1_000).max(1);
        let mut best: Option<(IndexDefinition, Value, Option<FilterExpr>, u64)> = None;
        for comparison in conjuncts(filter) {
            let FilterExpr::Comparison { column, op: ComparisonOp::Eq, value } = comparison else {
                continue;
            };
            if matches!(value, Value::Null) {
                return Ok(None);
            }
            if let Some(index) = self.catalog.find_index(table, &column.column)? {
                let residual = remove_conjunct(filter, comparison);
                let rows = estimate_eq_rows(&self.catalog, table_rows, &index);
                if best.as_ref().is_none_or(|(_, _, _, best_rows)| rows < *best_rows) {
                    best = Some((index, value.clone(), residual, rows));
                }
            }
        }
        Ok(best.map(|(index, value, residual, _)| (index, value, residual)))
    }

    fn range_access(&self, table: &str, filter: &FilterExpr) -> Result<Option<RangeAccessPlan>> {
        let mut best = None;
        for index in self.catalog.indexes_for_table(table)? {
            let mut lower = None;
            let mut upper = None;
            let mut used = Vec::new();
            for comparison in conjuncts(filter) {
                let FilterExpr::Comparison { column, op, value } = comparison else {
                    continue;
                };
                if !column.column.eq_ignore_ascii_case(index_first_column(&index.column)) {
                    continue;
                }
                match op {
                    ComparisonOp::Gt => {
                        lower = Some(RangeBound { value: value.clone(), inclusive: false });
                        used.push(comparison);
                    }
                    ComparisonOp::Gte => {
                        lower = Some(RangeBound { value: value.clone(), inclusive: true });
                        used.push(comparison);
                    }
                    ComparisonOp::Lt => {
                        upper = Some(RangeBound { value: value.clone(), inclusive: false });
                        used.push(comparison);
                    }
                    ComparisonOp::Lte => {
                        upper = Some(RangeBound { value: value.clone(), inclusive: true });
                        used.push(comparison);
                    }
                    ComparisonOp::Eq | ComparisonOp::NotEq => {}
                }
            }
            if lower.is_some() || upper.is_some() {
                let residual = remove_conjuncts(filter, &used);
                best = Some((index, lower, upper, residual));
                break;
            }
        }
        Ok(best)
    }
}
