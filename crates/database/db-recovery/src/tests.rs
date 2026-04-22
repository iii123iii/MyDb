use std::fs;

use db_buffer::PAGE_SIZE;
use db_common::next_identifier;
use db_wal::OperationLog;

use crate::recover_page_files;

#[test]
fn redoes_committed_pages_and_undoes_uncommitted_pages() {
    let dir = std::env::temp_dir().join(format!("db-recovery-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);
    let page_dir = dir.join("tables");
    let log = OperationLog::open(dir.join("operations.log")).expect("open log");
    let before = vec![b'b'; PAGE_SIZE];
    let after = vec![b'a'; PAGE_SIZE];
    let dirty = vec![b'd'; PAGE_SIZE];

    let committed = log.begin_statement("INSERT INTO t VALUES (1);").expect("prepare");
    log.append_page_before_image(committed, "users.pages", 0, Some(&before))
        .expect("before committed");
    log.append_page_after_image(committed, "users.pages", 0, Some(&after))
        .expect("after committed");
    log.commit_statement(committed).expect("commit");

    let pending = log.begin_statement("INSERT INTO t VALUES (2);").expect("prepare pending");
    log.append_page_before_image(pending, "users.pages", 1, None).expect("before pending");
    log.append_page_after_image(pending, "users.pages", 1, Some(&dirty)).expect("after pending");

    recover_page_files(&log, &page_dir).expect("recover pages");

    let bytes = fs::read(page_dir.join("users.pages")).expect("read recovered file");
    assert_eq!(bytes, after);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn undoing_missing_middle_page_clears_dirty_page_without_truncating_later_pages() {
    let dir = std::env::temp_dir().join(format!("db-recovery-middle-{:x?}", next_identifier()));
    let _ = fs::remove_dir_all(&dir);
    let page_dir = dir.join("tables");
    fs::create_dir_all(&page_dir).expect("create page dir");
    let log = OperationLog::open(dir.join("operations.log")).expect("open log");

    let first = vec![b'1'; PAGE_SIZE];
    let dirty = vec![b'd'; PAGE_SIZE];
    let last = vec![b'3'; PAGE_SIZE];
    let mut existing = Vec::new();
    existing.extend_from_slice(&first);
    existing.extend_from_slice(&dirty);
    existing.extend_from_slice(&last);
    fs::write(page_dir.join("users.pages"), existing).expect("write dirty pages");

    let pending = log.begin_statement("INSERT INTO t VALUES (2);").expect("prepare pending");
    log.append_page_before_image(pending, "users.pages", 1, None).expect("before pending");
    log.append_page_after_image(pending, "users.pages", 1, Some(&dirty)).expect("after pending");

    recover_page_files(&log, &page_dir).expect("recover pages");

    let bytes = fs::read(page_dir.join("users.pages")).expect("read recovered file");
    assert_eq!(&bytes[..PAGE_SIZE], &first);
    assert!(bytes[PAGE_SIZE..PAGE_SIZE * 2].iter().all(|byte| *byte == 0));
    assert_eq!(&bytes[PAGE_SIZE * 2..], &last);

    let _ = fs::remove_dir_all(&dir);
}
