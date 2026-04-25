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
        FilterExpr::IsNull { column, .. } if column_belongs_to_table(column, table) => {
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
    use db_catalog::{
        Catalog, IndexDefinition, IndexKind, IndexPrefixStats, IndexStats, OptimizerStats,
        TableDefinition, TableStats,
    };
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
                column_defaults: vec![None],
                primary_key: Vec::new(),
            })
            .expect("create table");
        catalog
            .create_index(IndexDefinition {
                name: "idx_users_id".to_string(),
                table: "users".to_string(),
                column: "id".to_string(),
                unique: false,
                kind: IndexKind::Secondary,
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

    #[test]
    fn chooses_more_selective_index_from_stats() {
        let catalog = users_catalog();
        catalog
            .create_index(IndexDefinition {
                name: "idx_users_age".to_string(),
                table: "users".to_string(),
                column: "age".to_string(),
                unique: false,
                kind: IndexKind::Secondary,
            })
            .expect("create age index");
        catalog
            .create_index(IndexDefinition {
                name: "idx_users_name".to_string(),
                table: "users".to_string(),
                column: "name".to_string(),
                unique: false,
                kind: IndexKind::Secondary,
            })
            .expect("create name index");
        let mut stats = OptimizerStats::default();
        stats.tables.insert("users".to_string(), TableStats { row_count: 1_000 });
        stats.indexes.insert(
            "idx_users_age".to_string(),
            IndexStats {
                row_count: 1_000,
                prefixes: vec![IndexPrefixStats {
                    prefix_len: 1,
                    distinct_count: 500,
                    null_count: 0,
                    min: None,
                    max: None,
                }],
            },
        );
        stats.indexes.insert(
            "idx_users_name".to_string(),
            IndexStats {
                row_count: 1_000,
                prefixes: vec![IndexPrefixStats {
                    prefix_len: 1,
                    distinct_count: 10,
                    null_count: 0,
                    min: None,
                    max: None,
                }],
            },
        );
        catalog.replace_optimizer_stats(stats).expect("stats");

        let plan = QueryPlanner::new(catalog)
            .plan(
                parse_sql("SELECT * FROM users WHERE name = 'alice' AND age = 42;").expect("parse"),
            )
            .expect("plan");
        let PhysicalPlan::Select { source, .. } = plan else {
            panic!("unexpected plan");
        };
        let PlannedSource::Table { access, .. } = source.as_ref() else {
            panic!("unexpected source");
        };
        assert!(matches!(access, TableAccess::IndexEq { index, .. } if index == "idx_users_age"));
    }

    #[test]
    fn plans_index_only_for_covered_projection() {
        let catalog = users_catalog();
        catalog
            .create_index(IndexDefinition {
                name: "idx_users_name_age".to_string(),
                table: "users".to_string(),
                column: "name,age".to_string(),
                unique: false,
                kind: IndexKind::Secondary,
            })
            .expect("create index");

        let plan = QueryPlanner::new(catalog)
            .plan(parse_sql("SELECT age FROM users WHERE name = 'alice';").expect("parse"))
            .expect("plan");
        let PhysicalPlan::Select { source, .. } = plan else {
            panic!("unexpected plan");
        };
        let PlannedSource::Table { access, .. } = source.as_ref() else {
            panic!("unexpected source");
        };
        assert!(
            matches!(access, TableAccess::IndexOnly { index, .. } if index == "idx_users_name_age")
        );
    }

    fn users_catalog() -> Catalog {
        let catalog = Catalog::new();
        catalog
            .create_table(TableDefinition {
                name: "users".to_string(),
                columns: vec![
                    ColumnSchema {
                        name: "name".to_string(),
                        column_type: ColumnType::Text,
                        nullable: false,
                    },
                    ColumnSchema {
                        name: "age".to_string(),
                        column_type: ColumnType::Integer,
                        nullable: false,
                    },
                ],
                column_defaults: vec![None, None],
                primary_key: Vec::new(),
            })
            .expect("create table");
        catalog
    }
}
