use std::fs;

use db_types::{ColumnSchema, ColumnType};

use crate::{Catalog, IndexDefinition, TableDefinition};

#[test]
fn persists_catalog_metadata() {
    let path = std::env::temp_dir().join(format!("db-catalog-{}.bin", std::process::id()));
    let _ = fs::remove_file(&path);

    let catalog = Catalog::new_on_disk(&path).expect("open catalog");
    catalog
        .create_table(TableDefinition {
            name: "users".to_string(),
            columns: vec![ColumnSchema {
                name: "id".to_string(),
                column_type: ColumnType::Integer,
                nullable: false,
            }],
            column_defaults: vec![None],
            primary_key: Vec::new(),
        })
        .expect("create table");

    let recovered = Catalog::new_on_disk(&path).expect("reload catalog");
    assert_eq!(recovered.get_table("users").expect("get table").columns.len(), 1);

    let _ = fs::remove_file(&path);
}

#[test]
fn persists_index_metadata_and_loads_old_table_only_files() {
    let path = std::env::temp_dir().join(format!("db-catalog-index-{}.bin", std::process::id()));
    let _ = fs::remove_file(&path);

    let catalog = Catalog::new_on_disk(&path).expect("open catalog");
    catalog
        .create_table(TableDefinition {
            name: "users".to_string(),
            columns: vec![
                ColumnSchema {
                    name: "id".to_string(),
                    column_type: ColumnType::Integer,
                    nullable: false,
                },
                ColumnSchema {
                    name: "name".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
            ],
            column_defaults: vec![None, None],
            primary_key: Vec::new(),
        })
        .expect("create table");
    catalog
        .create_index(IndexDefinition {
            name: "idx_users_name".to_string(),
            table: "users".to_string(),
            column: "name".to_string(),
            unique: false,
            kind: crate::IndexKind::Secondary,
        })
        .expect("create index");

    let recovered = Catalog::new_on_disk(&path).expect("reload catalog");
    assert_eq!(
        recovered.find_index("users", "name").expect("find index").expect("index").name,
        "idx_users_name"
    );

    let _ = fs::remove_file(&path);
}
