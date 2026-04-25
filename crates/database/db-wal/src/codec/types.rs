
#[derive(Debug, Default)]
pub(crate) struct DecodedLog {
    prepared_statements: HashMap<LogEntryId, String>,
    prepared_order: Vec<LogEntryId>,
    committed: HashSet<LogEntryId>,
    page_order: Vec<(LogEntryId, String, u64)>,
    pages: HashMap<(LogEntryId, String, u64), PageDelta>,
    before_seen: HashSet<(LogEntryId, String, u64)>,
    after_seen: HashSet<(LogEntryId, String, u64)>,
    distributed_order: Vec<[u8; ENTRY_ID_SIZE]>,
    distributed_states: HashMap<[u8; ENTRY_ID_SIZE], DistributedTxnState>,
}

impl DecodedLog {
    pub(crate) fn committed_statements(self) -> Vec<String> {
        let Self { mut prepared_statements, prepared_order, committed, .. } = self;
        prepared_order
            .into_iter()
            .filter(|entry_id| committed.contains(entry_id))
            .filter_map(|entry_id| prepared_statements.remove(&entry_id))
            .collect()
    }

    pub(crate) fn page_recovery_plan(self) -> PageRecoveryPlan {
        let Self {
            committed: committed_entries, page_order, pages, before_seen, after_seen, ..
        } = self;
        let mut committed = Vec::new();
        let mut uncommitted = Vec::new();
        for key in page_order {
            let Some(delta) = pages.get(&key).cloned() else {
                continue;
            };
            if committed_entries.contains(&delta.entry_id) {
                if after_seen.contains(&key) {
                    committed.push(delta);
                }
            } else if before_seen.contains(&key) {
                uncommitted.push(delta);
            }
        }
        PageRecoveryPlan { committed, uncommitted }
    }

    pub(crate) fn distributed_txn_states(self) -> Vec<DistributedTxnState> {
        let Self { distributed_order, distributed_states, .. } = self;
        distributed_order
            .into_iter()
            .filter_map(|distributed_id| distributed_states.get(&distributed_id).cloned())
            .collect()
    }

    pub(crate) fn committed_entries(self) -> HashSet<LogEntryId> {
        self.committed
    }
}
