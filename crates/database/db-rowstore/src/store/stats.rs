#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VacuumStats {
    pub scanned_versions: usize,
    pub removed_versions: usize,
    pub cleared_rolled_back_deletes: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowReplacement {
    pub old_row_id: u64,
    pub old_row: Row,
    pub new_row_id: u64,
    pub new_row: Row,
}

impl Default for RowStore {
    fn default() -> Self {
        Self::new()
    }
}
