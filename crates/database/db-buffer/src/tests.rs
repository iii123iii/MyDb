use std::fs;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};

use crate::PageStore;

#[test]
fn stores_records_in_pages() {
    let path = std::env::temp_dir().join(format!("db-page-{}.dat", std::process::id()));
    let _ = fs::remove_file(&path);
    let store = PageStore::open(&path).expect("open store");
    store.append_record(b"hello").expect("append one");
    store.append_record(b"world").expect("append two");
    let records = store.read_all_records().expect("read records");
    assert_eq!(records, vec![b"hello".to_vec(), b"world".to_vec()]);
    let _ = fs::remove_file(&path);
}

#[test]
fn detects_corrupted_slotted_page_checksum() {
    let path = std::env::temp_dir().join(format!("db-page-corrupt-{}.dat", std::process::id()));
    let _ = fs::remove_file(&path);
    let store = PageStore::open(&path).expect("open store");
    store.append_record(b"hello").expect("append record");

    let mut file = OpenOptions::new().read(true).write(true).open(&path).expect("open raw file");
    file.seek(SeekFrom::Start(100)).expect("seek");
    file.write_all(&[1]).expect("corrupt byte");
    file.flush().expect("flush corruption");

    let error = store.read_all_records().expect_err("expected checksum failure");
    assert!(error.message.contains("checksum"));
    let _ = fs::remove_file(&path);
}

#[test]
fn rejects_empty_records_and_corrupt_legacy_lengths() {
    let path =
        std::env::temp_dir().join(format!("db-page-legacy-corrupt-{}.dat", std::process::id()));
    let _ = fs::remove_file(&path);
    let store = PageStore::open(&path).expect("open store");

    let empty_error = store.append_record(b"").expect_err("empty records are unsupported");
    assert!(empty_error.message.contains("cannot be empty"));

    let mut page = vec![0_u8; 4096];
    page[..4].copy_from_slice(&(4093_u32).to_be_bytes());
    fs::write(&path, page).expect("write corrupt legacy page");

    let error = store.read_all_records().expect_err("corrupt length should be rejected");
    assert!(error.message.contains("exceed"));
    let _ = fs::remove_file(&path);
}
