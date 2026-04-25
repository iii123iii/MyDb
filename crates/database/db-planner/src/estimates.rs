pub fn access_estimate(access: &TableAccess) -> PlanEstimate {
    match access {
        TableAccess::Empty => PlanEstimate::new(0, 0.0),
        TableAccess::FullScan { estimate, .. }
        | TableAccess::IndexEq { estimate, .. }
        | TableAccess::IndexRange { estimate, .. }
        | TableAccess::IndexOnly { estimate, .. } => *estimate,
    }
}

pub fn source_estimate(source: &PlannedSource) -> PlanEstimate {
    match source {
        PlannedSource::Table { access, .. } => access_estimate(access),
        PlannedSource::NestedLoopJoin { estimate, .. }
        | PlannedSource::IndexNestedLoopJoin { estimate, .. }
        | PlannedSource::HashJoin { estimate, .. }
        | PlannedSource::SortMergeJoin { estimate, .. } => *estimate,
    }
}

fn estimate_eq_rows(catalog: &Catalog, table_rows: u64, index: &IndexDefinition) -> u64 {
    catalog
        .index_distinct_count(&index.name, 1)
        .ok()
        .flatten()
        .filter(|distinct| *distinct > 0)
        .map(|distinct| (table_rows / distinct).max(1))
        .unwrap_or_else(|| (table_rows / 10).max(1))
}
