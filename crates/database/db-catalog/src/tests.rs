use std::fs;

use db_types::{ColumnSchema, ColumnType};

use crate::{Catalog, TableDefinition};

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
        })
        .expect("create table");

    let recovered = Catalog::new_on_disk(&path).expect("reload catalog");
    assert_eq!(recovered.get_table("users").expect("get table").columns.len(), 1);

    let _ = fs::remove_file(&path);
}
