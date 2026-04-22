use std::fs::{self, OpenOptions};
use std::io::Write;

use crate::record::RECORD_PREPARE;
use crate::{DistributedTxnRole, DistributedTxnState, OperationLog};

#[test]
fn appends_and_loads_statements() {
    let temp = std::env::temp_dir().join(format!("db-wal-test-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    log.append_statement("CREATE TABLE t (id INT);").expect("append create");
    log.append_statement("INSERT INTO t VALUES (1);").expect("append insert");

    let entries = log.load_statements().expect("load statements");
    assert_eq!(entries.len(), 2);

    let _ = fs::remove_file(&temp);
}

#[test]
fn ignores_torn_tail() {
    let temp = std::env::temp_dir().join(format!("db-wal-tail-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    let entry_id = log.begin_statement("CREATE TABLE t (id INT);").expect("append prepare");
    log.commit_statement(entry_id).expect("append commit");

    let mut file = OpenOptions::new().append(true).open(&temp).expect("open raw log");
    file.write_all(&[RECORD_PREPARE, 0, 0]).expect("write torn tail");
    file.flush().expect("flush torn tail");

    let entries = log.load_statements().expect("load statements");
    assert_eq!(entries, vec!["CREATE TABLE t (id INT);".to_string()]);

    let _ = fs::remove_file(&temp);
}

#[test]
fn loads_page_recovery_plan_with_committed_and_uncommitted_deltas() {
    let temp = std::env::temp_dir().join(format!("db-wal-pages-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    let committed = log.begin_statement("INSERT INTO t VALUES (1);").expect("prepare");
    log.append_page_before_image(committed, "users.pages", 0, Some(b"before"))
        .expect("before image");
    log.append_page_after_image(committed, "users.pages", 0, Some(b"after")).expect("after image");
    log.commit_statement(committed).expect("commit");

    let pending = log.begin_statement("INSERT INTO t VALUES (2);").expect("prepare pending");
    log.append_page_before_image(pending, "users.pages", 1, None).expect("before none");
    log.append_page_after_image(pending, "users.pages", 1, Some(b"new-page"))
        .expect("after pending");

    let plan = log.load_page_recovery_plan().expect("load recovery plan");
    assert_eq!(plan.committed.len(), 1);
    assert_eq!(plan.committed[0].before.as_deref(), Some(b"before".as_slice()));
    assert_eq!(plan.committed[0].after.as_deref(), Some(b"after".as_slice()));
    assert_eq!(plan.uncommitted.len(), 1);
    assert!(plan.uncommitted[0].before.is_none());
    assert_eq!(plan.uncommitted[0].after.as_deref(), Some(b"new-page".as_slice()));

    let _ = fs::remove_file(&temp);
}

#[test]
fn loads_latest_distributed_transaction_states() {
    let temp = std::env::temp_dir().join(format!("db-wal-dist-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    let distributed_id = [7_u8; 16];
    let statement_entry_id = [9_u8; 16];
    log.append_distributed_txn_state(&DistributedTxnState {
        distributed_id,
        role: DistributedTxnRole::Coordinator,
        sql: "DELETE FROM users;".to_string(),
        statement_entry_id: Some(statement_entry_id),
        local_applied: false,
        remote_nodes: vec![2, 3],
        remote_applied: vec![2],
        completed: false,
    })
    .expect("append distributed state");
    log.append_distributed_txn_state(&DistributedTxnState {
        distributed_id,
        role: DistributedTxnRole::Coordinator,
        sql: "DELETE FROM users;".to_string(),
        statement_entry_id: Some(statement_entry_id),
        local_applied: true,
        remote_nodes: vec![2, 3],
        remote_applied: vec![2, 3],
        completed: true,
    })
    .expect("append distributed completion");

    let states = log.load_distributed_txn_states().expect("load distributed states");
    assert_eq!(states.len(), 1);
    assert!(states[0].local_applied);
    assert!(states[0].completed);
    assert_eq!(states[0].remote_applied, vec![2, 3]);

    let _ = fs::remove_file(&temp);
}

#[test]
fn reports_committed_entry_ids() {
    let temp = std::env::temp_dir().join(format!("db-wal-commit-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    let committed = log.begin_statement("INSERT INTO t VALUES (1);").expect("begin");
    log.commit_statement(committed).expect("commit");
    let pending = log.begin_statement("INSERT INTO t VALUES (2);").expect("begin pending");

    assert!(log.has_committed_entry(committed).expect("committed lookup"));
    assert!(!log.has_committed_entry(pending).expect("pending lookup"));

    let _ = fs::remove_file(&temp);
}

#[test]
fn checkpoint_compacts_committed_records_and_keeps_distributed_state() {
    let temp = std::env::temp_dir().join(format!("db-wal-checkpoint-{}.log", std::process::id()));
    let _ = fs::remove_file(&temp);

    let log = OperationLog::open(&temp).expect("open log");
    log.append_statement("CREATE TABLE t (id INT);").expect("append statement");
    let distributed_id = [3_u8; 16];
    log.append_distributed_txn_state(&DistributedTxnState {
        distributed_id,
        role: DistributedTxnRole::Coordinator,
        sql: "INSERT INTO t VALUES (1);".to_string(),
        statement_entry_id: None,
        local_applied: true,
        remote_nodes: vec![2],
        remote_applied: vec![2],
        completed: true,
    })
    .expect("append state");

    let before = log.len_bytes().expect("len before");
    let stats = log.checkpoint().expect("checkpoint");
    assert_eq!(stats.before_bytes, before);
    assert!(stats.after_bytes < before);
    assert!(log.load_statements().expect("load statements").is_empty());
    assert_eq!(log.load_distributed_txn_states().expect("load states").len(), 1);

    let _ = fs::remove_file(&temp);
}
