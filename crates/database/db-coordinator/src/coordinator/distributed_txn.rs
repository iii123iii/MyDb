impl DistributedTxnRecord {
    fn to_wal_state(&self) -> DistributedTxnState {
        DistributedTxnState {
            distributed_id: self.distributed_id,
            role: self.role,
            sql: self.sql.clone(),
            statement_entry_id: self.statement_entry_id,
            local_applied: self.local_applied,
            remote_nodes: self.remote_nodes.clone(),
            remote_applied: self.remote_applied.clone(),
            completed: self.completed,
        }
    }

    fn from_wal_state(state: DistributedTxnState) -> Self {
        Self {
            role: state.role,
            distributed_id: state.distributed_id,
            sql: state.sql,
            statement_entry_id: state.statement_entry_id,
            local_applied: state.local_applied,
            remote_nodes: state.remote_nodes,
            remote_applied: state.remote_applied,
            completed: state.completed,
        }
    }
}

