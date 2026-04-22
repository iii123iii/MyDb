use std::collections::HashSet;
use std::fs::{self, File, OpenOptions, create_dir_all};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use db_common::{DbError, Result, next_identifier};

use crate::codec::{decode_log, encode_distributed_txn_state};
use crate::record::{
    CheckpointStats, DistributedTxnState, ENTRY_ID_SIZE, LogEntryId, LogSequenceNumber,
    PageRecoveryPlan, RECORD_COMMIT, RECORD_DISTRIBUTED_TXN_STATE, RECORD_PAGE_AFTER,
    RECORD_PAGE_BEFORE, RECORD_PREPARE,
};

#[derive(Debug, Clone)]
pub struct OperationLog {
    path: Arc<PathBuf>,
    write_lock: Arc<Mutex<()>>,
    committed_entries: Arc<Mutex<HashSet<LogEntryId>>>,
}

impl OperationLog {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            create_dir_all(parent)?;
        }

        let _ = OpenOptions::new().create(true).append(true).read(true).open(&path)?;
        let committed_entries = read_log(&path)?.committed_entries();

        Ok(Self {
            path: Arc::new(path),
            write_lock: Arc::new(Mutex::new(())),
            committed_entries: Arc::new(Mutex::new(committed_entries)),
        })
    }

    pub fn append_statement(&self, sql: &str) -> Result<()> {
        let entry_id = self.begin_statement(sql)?;
        self.commit_statement(entry_id)
    }

    pub fn begin_statement(&self, sql: &str) -> Result<LogEntryId> {
        let entry_id = next_identifier();
        self.begin_statement_with_id(entry_id, sql)?;
        Ok(entry_id)
    }

    pub fn begin_statement_with_id(&self, entry_id: LogEntryId, sql: &str) -> Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| DbError::invalid_state("operation log lock poisoned"))?;
        let mut file = OpenOptions::new().append(true).open(self.path.as_path())?;
        let bytes = sql.as_bytes();
        let record_len = ENTRY_ID_SIZE
            .checked_add(bytes.len())
            .ok_or_else(|| DbError::invalid_input("statement too large for operation log"))?;
        let length = u32::try_from(record_len)
            .map_err(|_| DbError::invalid_input("statement too large for operation log"))?;

        file.write_all(&[RECORD_PREPARE])?;
        file.write_all(&length.to_be_bytes())?;
        file.write_all(&entry_id)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }

    pub fn commit_statement(&self, entry_id: LogEntryId) -> Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| DbError::invalid_state("operation log lock poisoned"))?;
        let mut file = OpenOptions::new().append(true).open(self.path.as_path())?;
        file.write_all(&[RECORD_COMMIT])?;
        file.write_all(&(ENTRY_ID_SIZE as u32).to_be_bytes())?;
        file.write_all(&entry_id)?;
        file.flush()?;
        file.sync_data()?;
        self.committed_entries
            .lock()
            .map_err(|_| DbError::invalid_state("operation log committed cache lock poisoned"))?
            .insert(entry_id);
        Ok(())
    }

    pub fn load_statements(&self) -> Result<Vec<String>> {
        Ok(read_log(self.path.as_path())?.committed_statements())
    }

    pub fn append_page_before_image(
        &self,
        entry_id: LogEntryId,
        file_path: &str,
        page_id: u64,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        self.append_page_image(RECORD_PAGE_BEFORE, entry_id, file_path, page_id, bytes)
    }

    pub fn append_page_after_image(
        &self,
        entry_id: LogEntryId,
        file_path: &str,
        page_id: u64,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        self.append_page_image(RECORD_PAGE_AFTER, entry_id, file_path, page_id, bytes)
    }

    pub fn load_page_recovery_plan(&self) -> Result<PageRecoveryPlan> {
        Ok(read_log(self.path.as_path())?.page_recovery_plan())
    }

    pub fn append_distributed_txn_state(&self, state: &DistributedTxnState) -> Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| DbError::invalid_state("operation log lock poisoned"))?;
        let mut file = OpenOptions::new().append(true).open(self.path.as_path())?;
        let payload = encode_distributed_txn_state(state)?;
        let length = u32::try_from(payload.len())
            .map_err(|_| DbError::invalid_input("distributed transaction state too large"))?;

        file.write_all(&[RECORD_DISTRIBUTED_TXN_STATE])?;
        file.write_all(&length.to_be_bytes())?;
        file.write_all(&payload)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }

    pub fn load_distributed_txn_states(&self) -> Result<Vec<DistributedTxnState>> {
        Ok(read_log(self.path.as_path())?.distributed_txn_states())
    }

    pub fn current_lsn(&self) -> Result<LogSequenceNumber> {
        self.len_bytes()
    }

    pub fn len_bytes(&self) -> Result<u64> {
        Ok(fs::metadata(self.path.as_path())?.len())
    }

    pub fn checkpoint(&self) -> Result<CheckpointStats> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| DbError::invalid_state("operation log lock poisoned"))?;
        let before_bytes = self.len_bytes()?;
        let retained = read_log(self.path.as_path())?.distributed_txn_states();
        let tmp_path = self.path.with_extension("log.checkpoint.tmp");
        {
            let mut file =
                OpenOptions::new().create(true).write(true).truncate(true).open(&tmp_path)?;
            for state in &retained {
                let payload = encode_distributed_txn_state(state)?;
                let length = u32::try_from(payload.len()).map_err(|_| {
                    DbError::invalid_input("distributed transaction state too large")
                })?;
                file.write_all(&[RECORD_DISTRIBUTED_TXN_STATE])?;
                file.write_all(&length.to_be_bytes())?;
                file.write_all(&payload)?;
            }
            file.flush()?;
            file.sync_data()?;
        }
        fs::rename(&tmp_path, self.path.as_path())?;
        if let Some(parent) = self.path.parent()
            && let Ok(dir) = OpenOptions::new().read(true).open(parent)
        {
            let _ = dir.sync_data();
        }
        let after_bytes = self.len_bytes()?;
        *self
            .committed_entries
            .lock()
            .map_err(|_| DbError::invalid_state("operation log committed cache lock poisoned"))? =
            read_log(self.path.as_path())?.committed_entries();
        Ok(CheckpointStats {
            checkpoint_lsn: before_bytes,
            before_bytes,
            after_bytes,
            retained_distributed_states: retained.len(),
        })
    }

    pub fn has_committed_entry(&self, entry_id: LogEntryId) -> Result<bool> {
        let committed_entries = self
            .committed_entries
            .lock()
            .map_err(|_| DbError::invalid_state("operation log committed cache lock poisoned"))?;
        Ok(committed_entries.contains(&entry_id))
    }

    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    fn append_page_image(
        &self,
        record_kind: u8,
        entry_id: LogEntryId,
        file_path: &str,
        page_id: u64,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| DbError::invalid_state("operation log lock poisoned"))?;
        let mut file = OpenOptions::new().append(true).open(self.path.as_path())?;
        let path_bytes = file_path.as_bytes();
        let image_len = bytes.map_or(0, <[u8]>::len);
        let record_len = ENTRY_ID_SIZE
            .checked_add(2)
            .and_then(|len| len.checked_add(path_bytes.len()))
            .and_then(|len| len.checked_add(8))
            .and_then(|len| len.checked_add(1))
            .and_then(|len| len.checked_add(if bytes.is_some() { 4 + image_len } else { 0 }))
            .ok_or_else(|| {
                DbError::invalid_input("page image record too large for operation log")
            })?;
        let length = u32::try_from(record_len)
            .map_err(|_| DbError::invalid_input("page image record too large for operation log"))?;
        let path_len = u16::try_from(path_bytes.len())
            .map_err(|_| DbError::invalid_input("page image path too long for operation log"))?;

        file.write_all(&[record_kind])?;
        file.write_all(&length.to_be_bytes())?;
        file.write_all(&entry_id)?;
        file.write_all(&path_len.to_be_bytes())?;
        file.write_all(path_bytes)?;
        file.write_all(&page_id.to_be_bytes())?;
        match bytes {
            Some(bytes) => {
                let image_len = u32::try_from(bytes.len()).map_err(|_| {
                    DbError::invalid_input("page image bytes too large for operation log")
                })?;
                file.write_all(&[1])?;
                file.write_all(&image_len.to_be_bytes())?;
                file.write_all(bytes)?;
            }
            None => file.write_all(&[0])?,
        }
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }
}

fn read_log(path: &Path) -> Result<crate::codec::DecodedLog> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    decode_log(&bytes)
}
