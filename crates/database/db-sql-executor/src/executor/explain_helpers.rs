fn describe_plan(plan: &PhysicalPlan) -> String {
    match plan {
        PhysicalPlan::Select { source, .. } => format!("SELECT {}", describe_source(source)),
        PhysicalPlan::Update { access, .. } => format!("UPDATE {}", describe_access(access)),
        PhysicalPlan::Delete { access, .. } => format!("DELETE {}", describe_access(access)),
        PhysicalPlan::Analyze { table } => table
            .as_ref()
            .map(|table| format!("ANALYZE {table}"))
            .unwrap_or_else(|| "ANALYZE".to_string()),
        PhysicalPlan::CreateTable { name, .. } => format!("CREATE TABLE {name}"),
        PhysicalPlan::CreateIndex { name, unique, .. } => {
            format!("CREATE {}INDEX {name}", if *unique { "UNIQUE " } else { "" })
        }
        PhysicalPlan::DropTable { name, .. } => format!("DROP TABLE {name}"),
        PhysicalPlan::AlterTableAddColumn { table, column, .. } => {
            format!("ALTER TABLE {table} ADD COLUMN {}", column.name)
        }
        PhysicalPlan::AlterTableDropColumn { table, column, .. } => {
            format!("ALTER TABLE {table} DROP COLUMN {column}")
        }
        PhysicalPlan::AlterTableRenameColumn { table, old_column, new_column } => {
            format!("ALTER TABLE {table} RENAME COLUMN {old_column} TO {new_column}")
        }
        PhysicalPlan::Insert { table, .. } | PhysicalPlan::InsertRows { table, .. } => {
            format!("INSERT {table}")
        }
        PhysicalPlan::Begin => "BEGIN".to_string(),
        PhysicalPlan::Commit => "COMMIT".to_string(),
        PhysicalPlan::Rollback => "ROLLBACK".to_string(),
        PhysicalPlan::Explain { plan, .. } => format!("EXPLAIN {}", describe_plan(plan)),
        PhysicalPlan::ShowTables => "SHOW TABLES".to_string(),
        PhysicalPlan::ShowSchema { table } => format!("SHOW SCHEMA {table}"),
        PhysicalPlan::ShowIndexes { table } => table
            .as_ref()
            .map(|table| format!("SHOW INDEXES {table}"))
            .unwrap_or_else(|| "SHOW INDEXES".to_string()),
        PhysicalPlan::Checkpoint => "CHECKPOINT".to_string(),
        PhysicalPlan::Vacuum => "VACUUM".to_string(),
        PhysicalPlan::BackupStart { path } => path
            .as_ref()
            .map(|path| format!("BACKUP START {path}"))
            .unwrap_or_else(|| "BACKUP START".to_string()),
        PhysicalPlan::BackupStatus => "BACKUP STATUS".to_string(),
        PhysicalPlan::BackupFinish => "BACKUP FINISH".to_string(),
        PhysicalPlan::ShowStorageStatus => "SHOW STORAGE STATUS".to_string(),
        PhysicalPlan::ShowReplicationStatus => "SHOW REPLICATION STATUS".to_string(),
        PhysicalPlan::ShowCompatibility => "SHOW COMPATIBILITY".to_string(),
        PhysicalPlan::AdvancedQuery(_) => "ADVANCED QUERY".to_string(),
        PhysicalPlan::AdvancedInsert(_) => "ADVANCED INSERT".to_string(),
        PhysicalPlan::AdvancedUpdate(_) => "ADVANCED UPDATE".to_string(),
        PhysicalPlan::AdvancedDelete(_) => "ADVANCED DELETE".to_string(),
    }
}

fn describe_source(source: &PlannedSource) -> String {
    match source {
        PlannedSource::Table { access, .. } => describe_access(access),
        PlannedSource::NestedLoopJoin { .. } => "nested-loop join".to_string(),
        PlannedSource::IndexNestedLoopJoin { inner_index, .. } => {
            format!("index nested-loop join using {inner_index}")
        }
        PlannedSource::HashJoin { build_left, .. } => {
            format!("hash join build {}", if *build_left { "left" } else { "right" })
        }
        PlannedSource::SortMergeJoin { .. } => "sort-merge join".to_string(),
    }
}

fn describe_access(access: &TableAccess) -> String {
    match access {
        TableAccess::Empty => "empty scan".to_string(),
        TableAccess::FullScan { table, .. } => format!("full scan on {table}"),
        TableAccess::IndexEq { table, index, .. } => {
            format!("index equality scan on {table} using {index}")
        }
        TableAccess::IndexRange { table, index, .. } => {
            format!("index range scan on {table} using {index}")
        }
        TableAccess::IndexOnly { table, index, .. } => {
            format!("index-only scan on {table} using {index}")
        }
    }
}

fn estimated_rows(plan: &PhysicalPlan) -> u64 {
    match plan {
        PhysicalPlan::Select { source, .. } => source_estimate(source).rows,
        PhysicalPlan::Update { access, .. } | PhysicalPlan::Delete { access, .. } => {
            db_planner::access_estimate(access).rows
        }
        _ => 0,
    }
}

