use db_catalog::{Catalog, IndexDefinition};
use db_common::Result;
use db_sql_parser::{
    ColumnRef, ComparisonOp, FilterExpr, JoinCondition, OrderByExpr, Projection, SelectSource,
    Statement, TableRef,
};
use db_types::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum PhysicalPlan {
    CreateTable {
        name: String,
        columns: Vec<db_types::ColumnSchema>,
    },
    CreateIndex {
        name: String,
        table: String,
        column: String,
    },
    Insert {
        table: String,
        columns: Option<Vec<String>>,
        values: Vec<Value>,
    },
    InsertRows {
        table: String,
        columns: Option<Vec<String>>,
        rows: Vec<Vec<Value>>,
    },
    Select {
        source: Box<PlannedSource>,
        projection: Projection,
        filter: Option<FilterExpr>,
        order_by: Vec<OrderByExpr>,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    Update {
        table: String,
        assignments: Vec<(String, Value)>,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
    Delete {
        table: String,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlannedSource {
    Table {
        table: TableRef,
        access: TableAccess,
        residual_filter: Option<FilterExpr>,
    },
    NestedLoopJoin {
        left: PlannedTable,
        right: PlannedTable,
        on: JoinCondition,
    },
    IndexNestedLoopJoin {
        outer: PlannedTable,
        inner: PlannedTable,
        inner_index: String,
        on: JoinCondition,
        inner_first: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedTable {
    pub table: TableRef,
    pub access: TableAccess,
    pub residual_filter: Option<FilterExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableAccess {
    Empty,
    FullScan {
        table: String,
    },
    IndexEq {
        table: String,
        index: String,
        value: Value,
    },
    IndexRange {
        table: String,
        index: String,
        lower: Option<RangeBound>,
        upper: Option<RangeBound>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeBound {
    pub value: Value,
    pub inclusive: bool,
}

#[derive(Debug, Clone)]
pub struct QueryPlanner {
    catalog: Catalog,
}

impl QueryPlanner {
    pub fn new(catalog: Catalog) -> Self {
        Self { catalog }
    }

    pub fn plan(&self, statement: Statement) -> Result<PhysicalPlan> {
        Ok(match statement {
            Statement::CreateTable { name, columns } => PhysicalPlan::CreateTable { name, columns },
            Statement::CreateIndex { name, table, column } => {
                PhysicalPlan::CreateIndex { name, table, column }
            }
            Statement::Insert { table, columns, values } => {
                PhysicalPlan::Insert { table, columns, values }
            }
            Statement::InsertRows { table, columns, rows } => {
                PhysicalPlan::InsertRows { table, columns, rows }
            }
            Statement::Select { source, projection, filter, order_by, limit, offset } => {
                let source = self.plan_source(*source, filter.as_ref())?;
                PhysicalPlan::Select {
                    source: Box::new(source),
                    projection,
                    filter,
                    order_by,
                    limit,
                    offset,
                }
            }
            Statement::Update { table, assignments, filter } => {
                let (access, residual_filter) = self.plan_table_access(&table, filter)?;
                PhysicalPlan::Update { table, assignments, access, residual_filter }
            }
            Statement::Delete { table, filter } => {
                let (access, residual_filter) = self.plan_table_access(&table, filter)?;
                PhysicalPlan::Delete { table, access, residual_filter }
            }
        })
    }

    fn plan_source(
        &self,
        source: SelectSource,
        filter: Option<&FilterExpr>,
    ) -> Result<PlannedSource> {
        match source {
            SelectSource::Table(table) => {
                let (access, residual_filter) =
                    self.plan_table_access(&table.name, filter.cloned())?;
                Ok(PlannedSource::Table { table, access, residual_filter })
            }
            SelectSource::InnerJoin { left, right, on } => {
                let left_filter = filter.and_then(|filter| filter_for_table(filter, &left));
                let right_filter = filter.and_then(|filter| filter_for_table(filter, &right));
                let left_access = self.plan_table_access(&left.name, left_filter)?;
                let left_plan = PlannedTable {
                    table: left.clone(),
                    access: left_access.0,
                    residual_filter: left_access.1,
                };
                let right_access = self.plan_table_access(&right.name, right_filter)?;
                let right_plan = PlannedTable {
                    table: right.clone(),
                    access: right_access.0,
                    residual_filter: right_access.1,
                };

                if let Some(index) = join_index(&self.catalog, &right, &on.right)? {
                    return Ok(PlannedSource::IndexNestedLoopJoin {
                        outer: left_plan,
                        inner: right_plan,
                        inner_index: index.name,
                        on,
                        inner_first: false,
                    });
                }
                if let Some(index) = join_index(&self.catalog, &left, &on.left)? {
                    return Ok(PlannedSource::IndexNestedLoopJoin {
                        outer: right_plan,
                        inner: left_plan,
                        inner_index: index.name,
                        on: JoinCondition { left: on.right, right: on.left },
                        inner_first: true,
                    });
                }
                Ok(PlannedSource::NestedLoopJoin { left: left_plan, right: right_plan, on })
            }
        }
    }

    fn plan_table_access(
        &self,
        table: &str,
        filter: Option<FilterExpr>,
    ) -> Result<(TableAccess, Option<FilterExpr>)> {
        let Some(filter) = filter else {
            return Ok((TableAccess::FullScan { table: table.to_string() }, None));
        };
        if has_null_equality(&filter) {
            return Ok((TableAccess::Empty, None));
        }

        if let Some((index, value, residual)) = self.equality_access(table, &filter)? {
            return Ok((
                TableAccess::IndexEq { table: table.to_string(), index: index.name, value },
                residual,
            ));
        }

        if let Some((index, lower, upper, residual)) = self.range_access(table, &filter)? {
            return Ok((
                TableAccess::IndexRange {
                    table: table.to_string(),
                    index: index.name,
                    lower,
                    upper,
                },
                residual,
            ));
        }

        Ok((TableAccess::FullScan { table: table.to_string() }, Some(filter)))
    }

    fn equality_access(
        &self,
        table: &str,
        filter: &FilterExpr,
    ) -> Result<Option<(IndexDefinition, Value, Option<FilterExpr>)>> {
        for comparison in conjuncts(filter) {
            let FilterExpr::Comparison { column, op: ComparisonOp::Eq, value } = comparison else {
                continue;
            };
            if matches!(value, Value::Null) {
                return Ok(None);
            }
            if let Some(index) = self.catalog.find_index(table, &column.column)? {
                let residual = remove_conjunct(filter, comparison);
                return Ok(Some((index, value.clone(), residual)));
            }
        }
        Ok(None)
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
                if !column.column.eq_ignore_ascii_case(&index.column) {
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

fn join_index(
    catalog: &Catalog,
    table: &TableRef,
    column: &ColumnRef,
) -> Result<Option<IndexDefinition>> {
    if column.table.as_deref().is_some_and(|qualifier| {
        !qualifier.eq_ignore_ascii_case(&table.name)
            && !table.alias.as_deref().is_some_and(|alias| alias.eq_ignore_ascii_case(qualifier))
    }) {
        return Ok(None);
    }
    catalog.find_index(&table.name, &column.column)
}

fn has_null_equality(filter: &FilterExpr) -> bool {
    match filter {
        FilterExpr::Comparison { op: ComparisonOp::Eq, value: Value::Null, .. } => true,
        FilterExpr::And(left, right) => has_null_equality(left) || has_null_equality(right),
        _ => false,
    }
}

fn conjuncts(filter: &FilterExpr) -> Vec<&FilterExpr> {
    match filter {
        FilterExpr::And(left, right) => {
            let mut values = conjuncts(left);
            values.extend(conjuncts(right));
            values
        }
        other => vec![other],
    }
}

fn remove_conjunct(filter: &FilterExpr, target: &FilterExpr) -> Option<FilterExpr> {
    remove_conjuncts(filter, &[target])
}

fn remove_conjuncts(filter: &FilterExpr, targets: &[&FilterExpr]) -> Option<FilterExpr> {
    if targets.contains(&filter) {
        return None;
    }
    match filter {
        FilterExpr::And(left, right) => {
            match (remove_conjuncts(left, targets), remove_conjuncts(right, targets)) {
                (Some(left), Some(right)) => Some(FilterExpr::And(Box::new(left), Box::new(right))),
                (Some(left), None) => Some(left),
                (None, Some(right)) => Some(right),
                (None, None) => None,
            }
        }
        other => Some(other.clone()),
    }
}

type RangeAccessPlan =
    (IndexDefinition, Option<RangeBound>, Option<RangeBound>, Option<FilterExpr>);

fn filter_for_table(filter: &FilterExpr, table: &TableRef) -> Option<FilterExpr> {
    match filter {
        FilterExpr::And(left, right) => {
            match (filter_for_table(left, table), filter_for_table(right, table)) {
                (Some(left), Some(right)) => Some(FilterExpr::And(Box::new(left), Box::new(right))),
                (Some(left), None) => Some(left),
                (None, Some(right)) => Some(right),
                (None, None) => None,
            }
        }
        FilterExpr::Comparison { column, .. } if column_belongs_to_table(column, table) => {
            Some(filter.clone())
        }
        _ => None,
    }
}

fn column_belongs_to_table(column: &ColumnRef, table: &TableRef) -> bool {
    column.table.as_deref().is_some_and(|qualifier| {
        qualifier.eq_ignore_ascii_case(&table.name)
            || table.alias.as_deref().is_some_and(|alias| alias.eq_ignore_ascii_case(qualifier))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_catalog::{Catalog, IndexDefinition, TableDefinition};
    use db_sql_parser::parse_sql;
    use db_types::{ColumnSchema, ColumnType};

    #[test]
    fn plans_null_equality_as_empty() {
        let catalog = Catalog::new();
        catalog
            .create_table(TableDefinition {
                name: "users".to_string(),
                columns: vec![ColumnSchema {
                    name: "id".to_string(),
                    column_type: ColumnType::Integer,
                    nullable: true,
                }],
            })
            .expect("create table");
        catalog
            .create_index(IndexDefinition {
                name: "idx_users_id".to_string(),
                table: "users".to_string(),
                column: "id".to_string(),
            })
            .expect("create index");
        let planner = QueryPlanner::new(catalog);
        let plan = planner
            .plan(parse_sql("SELECT * FROM users WHERE id = NULL;").expect("parse"))
            .expect("plan");
        let PhysicalPlan::Select { source, .. } = plan else {
            panic!("unexpected plan");
        };
        let PlannedSource::Table { access, .. } = source.as_ref() else {
            panic!("unexpected source");
        };
        assert_eq!(*access, TableAccess::Empty);
    }
}
