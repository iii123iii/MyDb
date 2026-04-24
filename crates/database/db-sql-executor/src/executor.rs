use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use db_catalog::{Catalog, IndexDefinition, TableDefinition};
use db_common::{DbError, Result};
use db_index::{BTreeIndex, IndexKey, IndexRangeBound};
use db_planner::{
    PhysicalPlan, PlannedSource, PlannedTable, QueryPlanner, RangeBound, TableAccess,
};
use db_rowstore::RowStore;
use db_sql_parser::{FilterExpr, OrderByExpr, Projection, Statement, TableRef};
use db_txn::{Transaction, TransactionManager};
use db_types::{ResultSet, Row};

use crate::helpers::{
    WorkingColumn, WorkingSet, apply_assignments, apply_offset_limit, apply_order_by,
    compare_values, normalize_insert_values, project_aggregates, project_rows,
    projection_has_aggregates, projection_has_non_aggregates, rebuild_index, resolve_join_column,
    row_matches, row_matches_single_table,
};

#[derive(Debug, Clone)]
pub struct SqlExecutor {
    catalog: Catalog,
    rowstore: RowStore,
    indexes: Arc<RwLock<HashMap<String, BTreeIndex>>>,
    transactions: Arc<TransactionManager>,
}

struct SelectPlan {
    source: PlannedSource,
    projection: Projection,
    filter: Option<FilterExpr>,
    order_by: Vec<OrderByExpr>,
    limit: Option<usize>,
    offset: Option<usize>,
}

impl SqlExecutor {
    pub fn new(catalog: Catalog, rowstore: RowStore) -> Self {
        Self {
            catalog,
            rowstore,
            indexes: Arc::new(RwLock::new(HashMap::new())),
            transactions: Arc::new(TransactionManager::new()),
        }
    }

    pub fn transactions(&self) -> &TransactionManager {
        &self.transactions
    }

    pub fn execute(&self, statement: Statement) -> Result<ResultSet> {
        let plan = QueryPlanner::new(self.catalog.clone()).plan(statement)?;
        self.execute_plan(plan)
    }

    pub fn execute_plan(&self, plan: PhysicalPlan) -> Result<ResultSet> {
        let txn = self.transactions.begin()?;
        let result = self.execute_inner(plan, txn);
        match result {
            Ok(result) => {
                let _ = self.transactions.commit(txn)?;
                Ok(result)
            }
            Err(error) => {
                let _ = self.transactions.rollback(txn)?;
                Err(error)
            }
        }
    }

    fn execute_inner(&self, plan: PhysicalPlan, txn: Transaction) -> Result<ResultSet> {
        match plan {
            PhysicalPlan::CreateTable { name, columns } => {
                let table = TableDefinition { name: name.clone(), columns };
                self.catalog.create_table(table.clone())?;
                self.rowstore.create_table(&table)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::CreateIndex { name, table, column } => {
                let index = IndexDefinition { name, table, column };
                self.catalog.create_index(index.clone())?;
                self.rebuild_index(&index, txn)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::Insert { table, columns, values } => {
                let definition = self.catalog.get_table(&table)?;
                let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                self.insert_indexes(&definition, row_id, txn)?;
                Ok(ResultSet::empty(1))
            }
            PhysicalPlan::InsertRows { table, columns, rows } => {
                let definition = self.catalog.get_table(&table)?;
                let mut affected_rows = 0;
                for values in rows {
                    let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                    let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                    self.insert_indexes(&definition, row_id, txn)?;
                    affected_rows += 1;
                }
                Ok(ResultSet::empty(affected_rows))
            }
            PhysicalPlan::Select { source, projection, filter, order_by, limit, offset } => self
                .execute_select(
                    SelectPlan { source: *source, projection, filter, order_by, limit, offset },
                    txn,
                ),
            PhysicalPlan::Update { table, assignments, access, residual_filter } => {
                let definition = self.catalog.get_table(&table)?;
                let visible_rows =
                    self.plan_rows(&definition, txn, &access, residual_filter.as_ref())?;
                let updates = visible_rows
                    .into_iter()
                    .map(|(row_id, row)| {
                        Ok((row_id, apply_assignments(&definition, row, &assignments)?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let affected_rows = self.rowstore.replace_rows_txn(
                    &definition,
                    txn,
                    Some(&self.transactions),
                    &updates,
                )?;

                self.rebuild_table_indexes(&definition, txn)?;

                Ok(ResultSet::empty(affected_rows))
            }
            PhysicalPlan::Delete { table, access, residual_filter } => {
                let definition = self.catalog.get_table(&table)?;
                let affected_rows = match (access, residual_filter.as_ref()) {
                    (_, Some(filter)) => {
                        let row_ids = self
                            .plan_rows(
                                &definition,
                                txn,
                                &TableAccess::FullScan { table },
                                Some(filter),
                            )?
                            .into_iter()
                            .map(|(row_id, _)| row_id)
                            .collect::<Vec<_>>();
                        self.rowstore.delete_row_ids_txn(
                            &definition,
                            txn,
                            Some(&self.transactions),
                            &row_ids,
                        )?
                    }
                    (access, None) => match &access {
                        TableAccess::FullScan { .. } => self.rowstore.delete_all_txn(
                            &definition,
                            txn,
                            Some(&self.transactions),
                        )?,
                        _ => {
                            let row_ids = self
                                .plan_rows(&definition, txn, &access, None)?
                                .into_iter()
                                .map(|(row_id, _)| row_id)
                                .collect::<Vec<_>>();
                            self.rowstore.delete_row_ids_txn(
                                &definition,
                                txn,
                                Some(&self.transactions),
                                &row_ids,
                            )?
                        }
                    },
                };

                self.rebuild_table_indexes(&definition, txn)?;

                Ok(ResultSet::empty(affected_rows))
            }
        }
    }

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
        if has_aggregates && projection_has_non_aggregates(&plan.projection) {
            return Err(DbError::invalid_input(
                "mixing aggregate and non-aggregate projections is not supported",
            ));
        }

        if !has_aggregates {
            apply_order_by(&mut working_set, &plan.order_by)?;
        }

        let (columns, mut rows) = if has_aggregates {
            project_aggregates(&working_set, &plan.projection)?
        } else {
            project_rows(&working_set, &plan.projection)?
        };

        apply_offset_limit(&mut rows, plan.offset, plan.limit);
        Ok(ResultSet { columns, rows, affected_rows: 0 })
    }

    fn materialize_source(&self, source: &PlannedSource, txn: Transaction) -> Result<WorkingSet> {
        match source {
            PlannedSource::Table { table, access, residual_filter } => {
                self.materialize_table(table, txn, access, residual_filter.as_ref())
            }
            PlannedSource::NestedLoopJoin { left, right, on } => {
                self.materialize_join(left, right, on, txn)
            }
            PlannedSource::IndexNestedLoopJoin { outer, inner, inner_index, on, inner_first } => {
                self.materialize_index_join(outer, inner, inner_index, on, *inner_first, txn)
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
        let left_index = resolve_join_column(&left_columns, &on.left, "JOIN")?;
        let right_index = resolve_join_column(&right_columns, &on.right, "JOIN")?;

        let mut rows = Vec::new();
        for left_row in &left_rows {
            let Some(left_value) = left_row.values.get(left_index) else {
                continue;
            };
            for right_row in &right_rows {
                let Some(right_value) = right_row.values.get(right_index) else {
                    continue;
                };
                if compare_values(left_value, right_value, db_sql_parser::ComparisonOp::Eq) {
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
        let outer_index = resolve_join_column(&outer_columns, &on.left, "JOIN")?;
        let inner_column_index = resolve_join_column(&inner_columns, &on.right, "JOIN")?;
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
                let Some(inner_value) = inner_row.values.get(inner_column_index) else {
                    continue;
                };
                if compare_values(value, inner_value, db_sql_parser::ComparisonOp::Eq) {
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

    fn lookup_index(&self, index_name: &str) -> Result<Option<BTreeIndex>> {
        let indexes = self
            .indexes
            .read()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        Ok(indexes.get(index_name).cloned())
    }

    pub fn rebuild_all_indexes(&self) -> Result<IndexRebuildStats> {
        let mut rebuilt = 0;
        let mut rows_indexed = 0;
        for table in self.catalog.table_names()? {
            let definition = self.catalog.get_table(&table)?;
            let stats = self.rebuild_table_indexes(
                &definition,
                Transaction { id: 0, state: db_txn::TxnState::Committed },
            )?;
            rebuilt += stats.indexes_rebuilt;
            rows_indexed += stats.rows_indexed;
        }
        Ok(IndexRebuildStats { indexes_rebuilt: rebuilt, rows_indexed })
    }

    fn insert_indexes(
        &self,
        definition: &TableDefinition,
        row_id: u64,
        txn: Transaction,
    ) -> Result<()> {
        let Some((_, row)) = self
            .rowstore
            .scan_txn_by_row_ids(definition, txn, Some(&self.transactions), &[row_id])?
            .into_iter()
            .next()
        else {
            return Ok(());
        };
        for index in self.catalog.indexes_for_table(&definition.name)? {
            let column_index = column_index(definition, &index.column)?;
            if let Some(value) = row.values.get(column_index) {
                self.ensure_index_loaded(&index)?.insert(value, row_id)?;
            }
        }
        Ok(())
    }

    fn rebuild_index(
        &self,
        index: &IndexDefinition,
        txn: Transaction,
    ) -> Result<IndexRebuildStats> {
        let definition = self.catalog.get_table(&index.table)?;
        let column_index = column_index(&definition, &index.column)?;
        let rows =
            self.rowstore.scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?;
        let rows_indexed = rows.len();
        rebuild_index(&self.ensure_index_loaded(index)?, rows, column_index)?;
        Ok(IndexRebuildStats { indexes_rebuilt: 1, rows_indexed })
    }

    fn rebuild_table_indexes(
        &self,
        definition: &TableDefinition,
        txn: Transaction,
    ) -> Result<IndexRebuildStats> {
        let rows =
            self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?;
        let rows_indexed = rows.len();
        let mut indexes_rebuilt = 0;
        for index in self.catalog.indexes_for_table(&definition.name)? {
            let column_index = column_index(definition, &index.column)?;
            rebuild_index(&self.ensure_index_loaded(&index)?, rows.clone(), column_index)?;
            indexes_rebuilt += 1;
        }
        Ok(IndexRebuildStats { indexes_rebuilt, rows_indexed })
    }

    fn ensure_index_loaded(&self, index: &IndexDefinition) -> Result<BTreeIndex> {
        let mut indexes = self
            .indexes
            .write()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        Ok(indexes.entry(index.name.clone()).or_insert_with(BTreeIndex::new).clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexRebuildStats {
    pub indexes_rebuilt: usize,
    pub rows_indexed: usize,
}

fn index_bound(bound: &RangeBound) -> IndexRangeBound {
    IndexRangeBound { key: IndexKey::from(&bound.value), inclusive: bound.inclusive }
}

fn column_index(definition: &TableDefinition, column: &str) -> Result<usize> {
    definition
        .columns
        .iter()
        .position(|candidate| candidate.name.eq_ignore_ascii_case(column))
        .ok_or_else(|| {
            DbError::invalid_input(format!("unknown index column '{}.{}'", definition.name, column))
        })
}
