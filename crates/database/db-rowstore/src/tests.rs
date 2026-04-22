use std::fs;

use db_catalog::TableDefinition;
use db_txn::TransactionManager;
use db_types::{ColumnSchema, ColumnType, Value};

use crate::RowStore;

fn users_table() -> TableDefinition {
    TableDefinition {
        name: "users".to_string(),
        columns: vec![ColumnSchema {
            name: "id".to_string(),
            column_type: ColumnType::Integer,
            nullable: false,
        }],
    }
}

#[test]
fn persists_rows_to_page_files() {
    let dir = std::env::temp_dir().join(format!("db-rowstore-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = RowStore::new_on_disk(&dir).expect("open rowstore");
    let table = users_table();
    store.create_table(&table).expect("create table");
    store.insert(&table, vec![Value::Integer(1)]).expect("insert");
    assert_eq!(store.scan(&table).expect("scan").len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn hides_uncommitted_rows_and_exposes_them_after_commit() {
    let store = RowStore::new();
    let table = users_table();
    let transactions = TransactionManager::new();
    store.create_table(&table).expect("create table");

    let writer = transactions.begin().expect("begin writer");
    let reader = transactions.begin().expect("begin reader");
    store.insert_txn(&table, vec![Value::Integer(1)], writer).expect("insert");

    assert_eq!(store.scan_txn(&table, writer, Some(&transactions)).expect("writer scan").len(), 1);
    assert_eq!(store.scan_txn(&table, reader, Some(&transactions)).expect("reader scan").len(), 0);

    let writer = transactions.commit(writer).expect("commit writer");
    assert_eq!(writer.state, db_txn::TxnState::Committed);
    assert_eq!(
        store.scan_txn(&table, reader, Some(&transactions)).expect("reader rescan").len(),
        1
    );
}

#[test]
fn rollback_restores_rows_after_delete() {
    let store = RowStore::new();
    let table = users_table();
    let transactions = TransactionManager::new();
    store.create_table(&table).expect("create table");
    store.insert(&table, vec![Value::Integer(1)]).expect("insert");

    let deleter = transactions.begin().expect("begin deleter");
    let observer = transactions.begin().expect("begin observer");
    assert_eq!(store.delete_all_txn(&table, deleter, Some(&transactions)).expect("delete"), 1);
    assert_eq!(
        store.scan_txn(&table, deleter, Some(&transactions)).expect("deleter scan").len(),
        0
    );
    assert_eq!(
        store.scan_txn(&table, observer, Some(&transactions)).expect("observer scan").len(),
        1
    );

    let _ = transactions.rollback(deleter).expect("rollback deleter");
    assert_eq!(
        store.scan_txn(&table, observer, Some(&transactions)).expect("observer rescan").len(),
        1
    );
}
