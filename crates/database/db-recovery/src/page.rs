use std::fs::{self, OpenOptions, create_dir_all};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use db_buffer::PAGE_SIZE;
use db_common::Result;
use db_wal::{OperationLog, PageDelta};

pub fn replayable_statements(log: &OperationLog) -> Result<Vec<String>> {
    log.load_statements()
}

pub fn recover_page_files(log: &OperationLog, page_dir: &Path) -> Result<()> {
    let plan = log.load_page_recovery_plan()?;

    for delta in plan.uncommitted.iter().rev() {
        apply_page_image(page_dir, delta, false)?;
    }
    for delta in &plan.committed {
        apply_page_image(page_dir, delta, true)?;
    }

    Ok(())
}

fn apply_page_image(page_dir: &Path, delta: &PageDelta, committed: bool) -> Result<()> {
    let image = if committed { delta.after.as_deref() } else { delta.before.as_deref() };
    let path = page_dir.join(&delta.file_path);

    match image {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                create_dir_all(parent)?;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&path)?;
            file.seek(SeekFrom::Start(delta.page_id * PAGE_SIZE as u64))?;
            file.write_all(bytes)?;
            file.flush()?;
            file.sync_data()?;
        }
        None => remove_page(&path, delta.page_id)?,
    }

    Ok(())
}

fn remove_page(path: &Path, page_id: u64) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }

    let file = OpenOptions::new().read(true).write(true).truncate(false).open(path)?;
    let file_len = file.metadata()?.len();
    let page_count = file_len / PAGE_SIZE as u64;
    if page_id >= page_count {
        return Ok(());
    }

    let target_len = page_id * PAGE_SIZE as u64;
    if page_id + 1 == page_count {
        file.set_len(target_len)?;
        if target_len == 0 {
            drop(file);
            fs::remove_file(path)?;
        }
    } else {
        let empty_page = vec![0_u8; PAGE_SIZE];
        let mut file = file;
        file.seek(SeekFrom::Start(target_len))?;
        file.write_all(&empty_page)?;
        file.flush()?;
        file.sync_data()?;
    }

    Ok(())
}
