pub(crate) const RECORD_PREPARE: u8 = 1;
pub(crate) const RECORD_COMMIT: u8 = 2;
pub(crate) const RECORD_PAGE_BEFORE: u8 = 3;
pub(crate) const RECORD_PAGE_AFTER: u8 = 4;
pub(crate) const RECORD_DISTRIBUTED_TXN_STATE: u8 = 5;
pub(crate) const ENTRY_ID_SIZE: usize = 16;

pub type LogEntryId = [u8; ENTRY_ID_SIZE];
pub type LogSequenceNumber = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageDelta {
    pub entry_id: LogEntryId,
    pub file_path: String,
    pub page_id: u64,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRecoveryPlan {
    pub committed: Vec<PageDelta>,
    pub uncommitted: Vec<PageDelta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributedTxnRole {
    Coordinator,
    Participant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistributedTxnState {
    pub distributed_id: [u8; ENTRY_ID_SIZE],
    pub role: DistributedTxnRole,
    pub sql: String,
    pub statement_entry_id: Option<LogEntryId>,
    pub local_applied: bool,
    pub remote_nodes: Vec<u64>,
    pub remote_applied: Vec<u64>,
    pub completed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CheckpointStats {
    pub checkpoint_lsn: LogSequenceNumber,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub retained_distributed_states: usize,
}
