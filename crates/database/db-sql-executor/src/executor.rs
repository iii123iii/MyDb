use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use db_catalog::{Catalog, TableDefinition};
use db_common::{DbError, Result};
use db_index::HashIndex;
use db_rowstore::RowStore;
use db_sql_parser::{FilterExpr, OrderByExpr, Projection, SelectSource, Statement, TableRef};
use db_txn::{Transaction, TransactionManager};
use db_types::{ResultSet, Row};

use crate::helpers::{
    WorkingColumn, WorkingSet, apply_assignments, apply_offset_limit, apply_order_by,
    compare_values, indexed_lookup_value, normalize_insert_values, project_aggregates,
    project_rows, projection_has_aggregates, projection_has_non_aggregates, rebuild_index,
    resolve_join_column, row_matches, row_matches_single_table,
};

#[derive(Debug, Clone)]
pub struct SqlExecutor {
    catalog: Catalog,
    rowstore: RowStore,
    indexes: Arc<RwLock<HashMap<String, HashIndex>>>,
    transactions: Arc<TransactionManager>,
}

struct SelectPlan {
    source: SelectSource,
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

    pub fn execute(&self, statement: Statement) -> Result<ResultSet> {
        let txn = self.transactions.begin()?;
        let result = self.execute_inner(statement, txn);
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

    fn execute_inner(&self, statement: Statement, txn: Transaction) -> Result<ResultSet> {
        match statement {
            Statement::CreateTable { name, columns } => {
                let table = TableDefinition { name: name.clone(), columns };
                self.catalog.create_table(table.clone())?;
                self.rowstore.create_table(&table)?;
                let mut indexes = self
                    .indexes
                    .write()
                    .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
                indexes.insert(name, HashIndex::new());
                Ok(ResultSet::empty(0))
            }
            Statement::Insert { table, columns, values } => {
                let definition = self.catalog.get_table(&table)?;
                let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                let primary_value = values.first().cloned();
                let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                if let Some(primary_value) = primary_value {
                    let indexes = self
                        .indexes
                        .read()
                        .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
                    if let Some(index) = indexes.get(&table) {
                        index.insert(&primary_value, row_id)?;
                    }
                }
                Ok(ResultSet::empty(1))
            }
            Statement::InsertRows { table, columns, rows } => {
                let definition = self.catalog.get_table(&table)?;
                let mut affected_rows = 0;
                for values in rows {
                    let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                    let primary_value = values.first().cloned();
                    let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                    if let Some(primary_value) = primary_value {
                        let indexes = self
                            .indexes
                            .read()
                            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
                        if let Some(index) = indexes.get(&table) {
                            index.insert(&primary_value, row_id)?;
                        }
                    }
                    affected_rows += 1;
                }
                Ok(ResultSet::empty(affected_rows))
            }
            Statement::Select { source, projection, filter, order_by, limit, offset } => self
                .execute_select(
                    SelectPlan { source: *source, projection, filter, order_by, limit, offset },
                    txn,
                ),
            Statement::Update { table, assignments, filter } => {
                let definition = self.catalog.get_table(&table)?;
                let visible_rows = self.plan_rows(&definition, txn, filter.as_ref())?;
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

                if let Some(index) = self.lookup_index(&table)? {
                    rebuild_index(
                        &index,
                        self.rowstore.scan_txn_with_row_ids(
                            &definition,
                            txn,
                            Some(&self.transactions),
                        )?,
                    )?;
                }

                Ok(ResultSet::empty(affected_rows))
            }
            Statement::Delete { table, filter } => {
                let definition = self.catalog.get_table(&table)?;
                let affected_rows = match filter.as_ref() {
                    Some(filter) => self.rowstore.delete_where_txn(
                        &definition,
                        txn,
                        Some(&self.transactions),
                        |row| row_matches_single_table(&definition, row, filter),
                    )?,
                    None => {
                        self.rowstore.delete_all_txn(&definition, txn, Some(&self.transactions))?
                    }
                };

                if let Some(index) = self.lookup_index(&table)? {
                    rebuild_index(
                        &index,
                        self.rowstore.scan_txn_with_row_ids(
                            &definition,
                            txn,
                            Some(&self.transactions),
                        )?,
                    )?;
                }

                Ok(ResultSet::empty(affected_rows))
            }
        }
    }

    fn execute_select(&self, plan: SelectPlan, txn: Transaction) -> Result<ResultSet> {
        let mut working_set = self.materialize_source(&plan.source, txn)?;
        if let Some(filter) = plan.filter.as_ref() {
            working_set.rows.retain(|row| row_matches(&working_set.columns, row, filter));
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

    fn materialize_source(&self, source: &SelectSource, txn: Transaction) -> Result<WorkingSet> {
        match source {
            SelectSource::Table(table) => self.materialize_table(table, txn),
            SelectSource::InnerJoin { left, right, on } => {
                self.materialize_join(left, right, on, txn)
            }
        }
    }

    fn materialize_table(&self, table: &TableRef, txn: Transaction) -> Result<WorkingSet> {
        let definition = self.catalog.get_table(&table.name)?;
        let rows =
            self.plan_rows(&definition, txn, None)?.into_iter().map(|(_, row)| row).collect();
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
        left: &TableRef,
        right: &TableRef,
        on: &db_sql_parser::JoinCondition,
        txn: Transaction,
    ) -> Result<WorkingSet> {
        let left_definition = self.catalog.get_table(&left.name)?;
        let right_definition = self.catalog.get_table(&right.name)?;
        let left_rows = self
            .plan_rows(&left_definition, txn, None)?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();
        let right_rows = self
            .plan_rows(&right_definition, txn, None)?
            .into_iter()
            .map(|(_, row)| row)
            .collect::<Vec<_>>();

        let left_columns = left_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: left.name.clone(),
                table_alias: left.alias.clone(),
            })
            .collect::<Vec<_>>();
        let right_columns = right_definition
            .columns
            .iter()
            .cloned()
            .map(|schema| WorkingColumn {
                schema,
                table_name: right.name.clone(),
                table_alias: right.alias.clone(),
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

    fn plan_rows(
        &self,
        definition: &TableDefinition,
        txn: Transaction,
        filter: Option<&FilterExpr>,
    ) -> Result<Vec<(u64, Row)>> {
        let Some(filter) = filter else {
            return self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions));
        };

        let candidate_rows = match indexed_lookup_value(definition, filter) {
            Some(value) => match self.lookup_index(&definition.name)? {
                Some(index) => {
                    let row_ids = index.lookup(value)?;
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
            },
            None => {
                self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?
            }
        };

        Ok(candidate_rows
            .into_iter()
            .filter(|(_, row)| row_matches_single_table(definition, row, filter))
            .collect())
    }

    fn lookup_index(&self, table: &str) -> Result<Option<HashIndex>> {
        let indexes = self
            .indexes
            .read()
            .map_err(|_| DbError::invalid_state("index registry lock poisoned"))?;
        Ok(indexes.get(table).cloned())
    }
}
