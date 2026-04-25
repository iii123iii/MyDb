use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;

use db_common::next_identifier;
use db_sql_parser::{FilterExpr, parse_sql};
use db_types::Value;
use db_wal::{DistributedTxnRole, DistributedTxnState, OperationLog};

use super::primary_filter_value;
use crate::DatabaseCoordinator;
use crate::route::DEFAULT_SHARD_COUNT;

#[test]
fn recovers_from_catalog_and_page_files_without_wal_replay() {
    let dir = std::env::temp_dir().join(format!("db-coordinator-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 'alice');").expect("insert row");

    fs::write(dir.join("operations.log"), b"").expect("clear wal");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("recover coordinator");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rebuilds_cataloged_indexes_after_restart() {
    let dir = std::env::temp_dir().join(format!("db-index-rebuild-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 10), (2, 20);").expect("insert");
    coordinator.execute_sql("CREATE INDEX idx_users_age ON users (age);").expect("index");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("restart");
    let rows =
        recovered.execute_sql("SELECT id FROM users WHERE age = 20;").expect("indexed select");
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(recovered.rebuild_all_indexes().expect("stats").indexes_rebuilt, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn loads_persisted_index_snapshot_after_restart() {
    let dir = std::env::temp_dir().join(format!("db-index-snapshot-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 10), (2, 20);").expect("insert");
    coordinator.execute_sql("CREATE INDEX idx_users_age ON users (age);").expect("index");
    assert!(dir.join("indexes").exists());
    coordinator.execute_sql("CHECKPOINT;").expect("checkpoint indexes");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("restart");
    let stats = recovered.index_recovery_stats().expect("index recovery stats");
    assert!(stats.snapshots_loaded >= 1);
    assert_eq!(stats.fallback_rebuilds, 0);
    let rows =
        recovered.execute_sql("SELECT id FROM users WHERE age = 20;").expect("indexed select");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_index_snapshot_falls_back_to_rebuild() {
    let dir = std::env::temp_dir().join(format!("db-index-corrupt-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 10), (2, 20);").expect("insert");
    coordinator.execute_sql("CREATE INDEX idx_users_age ON users (age);").expect("index");
    coordinator.execute_sql("CHECKPOINT;").expect("checkpoint indexes");

    let index_file = fs::read_dir(dir.join("indexes"))
        .expect("read index dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("idx"))
        .expect("index snapshot");
    let mut bytes = fs::read(&index_file).expect("read index snapshot");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&index_file, bytes).expect("write corrupt index snapshot");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("restart with corrupt index");
    let stats = recovered.index_recovery_stats().expect("index recovery stats");
    assert!(stats.errors >= 1);
    assert!(stats.fallback_rebuilds >= 1);
    let rows =
        recovered.execute_sql("SELECT id FROM users WHERE age = 20;").expect("indexed select");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dirty_index_marker_defers_snapshot_until_checkpoint() {
    let dir = std::env::temp_dir().join(format!("db-index-dirty-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("CREATE INDEX idx_users_age ON users (age);").expect("index");
    let dirty_file = dir.join("indexes").join("users__idx_users_age.dirty");
    let index_file = dir.join("indexes").join("users__idx_users_age.idx");
    assert!(dirty_file.exists());
    assert!(!index_file.exists());

    coordinator.execute_sql("INSERT INTO users VALUES (1, 10);").expect("insert");
    assert!(dirty_file.exists());
    assert!(!index_file.exists());

    coordinator.execute_sql("CHECKPOINT;").expect("checkpoint");
    assert!(!dirty_file.exists());
    assert!(index_file.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dirty_index_marker_forces_rebuild_on_restart() {
    let dir = std::env::temp_dir().join(format!("db-index-dirty-rebuild-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("CREATE INDEX idx_users_age ON users (age);").expect("index");
    coordinator.execute_sql("CHECKPOINT;").expect("checkpoint clean snapshot");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 10);").expect("insert after snapshot");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("restart with dirty marker");
    let stats = recovered.index_recovery_stats().expect("index recovery stats");
    assert!(stats.dirty_marker_rebuilds >= 1);
    assert!(stats.fallback_rebuilds >= 1);
    let rows =
        recovered.execute_sql("SELECT id FROM users WHERE age = 10;").expect("indexed select");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deterministic_sql_recovery_simulation_matches_reference_count() {
    let dir = std::env::temp_dir().join(format!("db-sim-recovery-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let mut coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE items (id INT NOT NULL, value INT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("CREATE INDEX idx_items_value ON items (value);").expect("index");

    let mut seed = 0x5eed_u64;
    let mut live = std::collections::BTreeMap::<i32, usize>::new();
    for step in 0..96 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let id = (seed % 32) as i32;
        if seed & 1 == 0 {
            let _ =
                coordinator.execute_sql(&format!("INSERT INTO items VALUES ({id}, {});", id * 2));
            *live.entry(id).or_default() += 1;
        } else {
            coordinator
                .execute_sql(&format!("DELETE FROM items WHERE id = {id};"))
                .expect("delete");
            live.remove(&id);
        }
        if step % 17 == 0 {
            coordinator = DatabaseCoordinator::with_storage(&dir).expect("restart coordinator");
        }
    }

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("final restart");
    let rows = recovered.execute_sql("SELECT * FROM items;").expect("select rows");
    let expected_rows = live.values().sum::<usize>();
    assert_eq!(rows.rows.len(), expected_rows);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn replays_only_committed_wal_entries() {
    let path = std::env::temp_dir().join(format!("db-coordinator-{}.log", std::process::id()));
    let _ = fs::remove_file(&path);

    let coordinator = DatabaseCoordinator::with_operation_log(&path).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");

    let log = OperationLog::open(&path).expect("open wal");
    let _ = log.begin_statement("INSERT INTO users VALUES (99);").expect("append prepare");

    let recovered = DatabaseCoordinator::with_operation_log(&path).expect("recover coordinator");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 0);

    let mut file = OpenOptions::new().append(true).open(&path).expect("open raw wal");
    file.write_all(&[1, 0, 0]).expect("append torn wal tail");
    file.flush().expect("flush torn wal tail");

    let recovered =
        DatabaseCoordinator::with_operation_log(&path).expect("recover after torn tail");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 0);

    let _ = fs::remove_file(&path);
}

#[test]
fn recovers_committed_page_image_after_page_corruption() {
    let dir = std::env::temp_dir().join(format!("db-coordinator-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1);").expect("insert row");

    let table_path = dir.join("tables").join("users.pages");
    let original = fs::read(&table_path).expect("read original page");
    let mut corrupted = original.clone();
    corrupted[128] ^= 1;
    fs::write(&table_path, &corrupted).expect("write corrupted page");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("recover coordinator");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(fs::read(&table_path).expect("read repaired page"), original);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn undoes_uncommitted_dirty_page_using_before_image() {
    let dir = std::env::temp_dir().join(format!("db-coordinator-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1);").expect("insert row");

    let table_path = dir.join("tables").join("users.pages");
    let original = fs::read(&table_path).expect("read original page");
    let mut dirty = original.clone();
    dirty[256] ^= 1;

    let log = OperationLog::open(dir.join("operations.log")).expect("open wal");
    let entry_id = log.begin_statement("INSERT INTO users VALUES (2);").expect("begin dirty write");
    log.append_page_before_image(entry_id, "users.pages", 0, Some(&original))
        .expect("append before image");
    log.append_page_after_image(entry_id, "users.pages", 0, Some(&dirty))
        .expect("append after image");
    fs::write(&table_path, &dirty).expect("write dirty page");

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("recover coordinator");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(fs::read(&table_path).expect("read undone page"), original);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn records_shard_and_replication_route_for_mutations() {
    let coordinator = DatabaseCoordinator::new();
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (7, 'alice');").expect("insert row");

    let route =
        coordinator.last_execution_route().expect("read route").expect("route should be recorded");
    assert_eq!(route.table.as_deref(), Some("users"));

    let target = route.target.expect("target shard should be present");
    assert!(target.shard_id < DEFAULT_SHARD_COUNT);
    assert_eq!(target.node_id, 1);

    let replication = route.replication.expect("replication metadata should be present");
    assert_eq!(replication.leader_id, target.node_id);
    assert!(replication.healthy_replicas >= replication.quorum_size);
    assert_eq!(replication.replica_count, 3);
}

#[test]
fn recovery_does_not_reapply_committed_coordinator_local_work() {
    let path = std::env::temp_dir().join(format!("db-coordinator-dist-{}.log", std::process::id()));
    let _ = fs::remove_file(&path);

    let coordinator = DatabaseCoordinator::with_operation_log(&path).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");

    let log = OperationLog::open(&path).expect("open wal");
    let statement_entry_id = next_identifier();
    log.begin_statement_with_id(statement_entry_id, "INSERT INTO users VALUES (1);")
        .expect("begin statement with id");
    log.commit_statement(statement_entry_id).expect("commit statement");
    let distributed_id = next_identifier();
    log.append_distributed_txn_state(&DistributedTxnState {
        distributed_id,
        role: DistributedTxnRole::Coordinator,
        sql: "INSERT INTO users VALUES (1);".to_string(),
        statement_entry_id: Some(statement_entry_id),
        local_applied: false,
        remote_nodes: Vec::new(),
        remote_applied: Vec::new(),
        completed: false,
    })
    .expect("append distributed state");

    let recovered = DatabaseCoordinator::with_operation_log(&path).expect("recover coordinator");
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_file(&path);
}

#[test]
fn participant_retries_are_noops_after_committed_wal_entry() {
    let path =
        std::env::temp_dir().join(format!("db-coordinator-participant-{}.log", std::process::id()));
    let _ = fs::remove_file(&path);

    let coordinator = DatabaseCoordinator::with_operation_log(&path).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");

    let log = OperationLog::open(&path).expect("open wal");
    let statement_entry_id = next_identifier();
    let distributed_id = next_identifier();
    log.begin_statement_with_id(statement_entry_id, "INSERT INTO users VALUES (1);")
        .expect("begin participant statement");
    log.commit_statement(statement_entry_id).expect("commit participant statement");
    log.append_distributed_txn_state(&DistributedTxnState {
        distributed_id,
        role: DistributedTxnRole::Participant,
        sql: "INSERT INTO users VALUES (1);".to_string(),
        statement_entry_id: Some(statement_entry_id),
        local_applied: false,
        remote_nodes: Vec::new(),
        remote_applied: Vec::new(),
        completed: false,
    })
    .expect("append participant state");

    let recovered = DatabaseCoordinator::with_operation_log(&path).expect("recover coordinator");
    let result = recovered
        .execute_local_sql_with_distributed_id("INSERT INTO users VALUES (1);", distributed_id)
        .expect("distributed no-op");
    assert_eq!(result.affected_rows, 0);
    let rows = recovered.execute_sql("SELECT * FROM users;").expect("select rows");
    assert_eq!(rows.rows.len(), 1);

    let _ = fs::remove_file(&path);
}

#[test]
fn restores_replica_log_from_disk_after_restart() {
    let dir = std::env::temp_dir().join(format!("db-replica-restore-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator.execute_sql("CREATE TABLE users (id INT NOT NULL);").expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1);").expect("insert row");
    assert!(coordinator.replica_log_len("users", 1).expect("replica log len") > 0);

    let recovered = DatabaseCoordinator::with_storage(&dir).expect("recover coordinator");
    assert!(recovered.replica_log_len("users", 1).expect("replica log len") > 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn routes_reads_by_primary_key_filter() {
    let coordinator = DatabaseCoordinator::new();
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("SELECT * FROM users WHERE id = 11;").expect("select rows");

    let route =
        coordinator.last_execution_route().expect("read route").expect("route should be recorded");
    assert_eq!(route.table.as_deref(), Some("users"));
    assert!(route.replication.is_none());

    let select_target = route.target.expect("select should target a shard");
    assert_eq!(select_target.node_id, 1);
    assert!(select_target.shard_id < DEFAULT_SHARD_COUNT);
}

#[test]
fn qualified_primary_key_filter_uses_shard_fast_path() {
    let statement = parse_sql("SELECT * FROM users WHERE users.id = 11;").expect("parse select");
    let db_sql_parser::Statement::Select { filter, .. } = statement else {
        panic!("expected select");
    };
    let Some(FilterExpr::Comparison { .. }) = filter.as_ref() else {
        panic!("expected comparison filter");
    };
    assert_eq!(primary_filter_value(filter.as_ref()), Some(&Value::Integer(11)));
}

#[test]
fn distributed_inner_join_is_rejected_instead_of_single_shard_execution() {
    let cluster_nodes =
        HashMap::from([(1_u64, "127.0.0.1:1".to_string()), (2_u64, "127.0.0.1:2".to_string())]);
    let coordinator = DatabaseCoordinator::new_with_topology(
        1,
        cluster_nodes,
        "admin".to_string(),
        "admin".to_string(),
    );
    let statement =
        parse_sql("SELECT users.id FROM users INNER JOIN posts ON users.id = posts.user_id;")
            .expect("parse join");

    let error = super::block_on_coordinator(coordinator.execute_statement(
        statement,
        "SELECT users.id FROM users INNER JOIN posts ON users.id = posts.user_id;",
        true,
    ))
    .expect_err("distributed join should be rejected");
    assert!(error.to_string().contains("distributed INNER JOIN"));
}

#[test]
fn executes_multi_statement_batch() {
    let coordinator = DatabaseCoordinator::new();
    let results = coordinator
        .execute_sql_batch(
            "CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);
             INSERT INTO users VALUES (1, 'alice'), (2, 'bob');
             SELECT name FROM users ORDER BY id;",
        )
        .expect("execute batch");

    assert_eq!(results.len(), 3);
    assert_eq!(results[0].affected_rows, 0);
    assert_eq!(results[1].affected_rows, 2);
    assert_eq!(results[2].rows.len(), 2);
}

#[test]
fn admin_status_and_compatibility_commands_return_rows() {
    let coordinator = DatabaseCoordinator::new();
    let storage = coordinator.execute_sql("SHOW STORAGE STATUS;").expect("show storage status");
    assert_eq!(storage.rows.len(), 1);

    let compatibility = coordinator.execute_sql("SHOW COMPATIBILITY;").expect("show compatibility");
    assert!(compatibility.rows.len() >= 4);

    let replication =
        coordinator.execute_sql("SHOW REPLICATION STATUS;").expect("show replication status");
    assert!(replication.columns.iter().any(|column| column.name == "mode"));
}

#[test]
fn online_backup_creates_manifested_directory_snapshot() {
    let dir = std::env::temp_dir().join(format!("db-backup-source-{:x?}", next_identifier()));
    let backup_dir =
        std::env::temp_dir().join(format!("db-backup-target-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&backup_dir);

    let coordinator = DatabaseCoordinator::with_storage(&dir).expect("open coordinator");
    coordinator
        .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create table");
    coordinator.execute_sql("INSERT INTO users VALUES (1, 'alice');").expect("insert");
    coordinator.execute_sql("CREATE INDEX idx_users_name ON users (name);").expect("index");

    let sql = format!("BACKUP START '{}';", backup_dir.display());
    let result = coordinator.execute_sql(&sql).expect("backup start");
    assert_eq!(result.rows.len(), 1);
    assert!(backup_dir.join("backup.manifest").exists());
    assert!(backup_dir.join("catalog.meta").exists());
    assert!(backup_dir.join("operations.log").exists());
    assert!(backup_dir.join("tables").join("users.pages").exists());
    assert!(backup_dir.join("indexes").exists());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&backup_dir);
}
