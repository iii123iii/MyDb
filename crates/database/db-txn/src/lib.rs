use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use db_common::Result;
pub use db_mvcc::TxnState;
use db_mvcc::{SYSTEM_TXN_ID, TxnId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transaction {
    pub id: TxnId,
    pub state: TxnState,
}

#[derive(Debug, Default)]
pub struct TransactionManager {
    next_id: AtomicU64,
    states: DashMap<TxnId, TxnState>,
}

impl TransactionManager {
    pub fn new() -> Self {
        Self { next_id: AtomicU64::new(1), states: DashMap::new() }
    }

    pub fn begin(&self) -> Result<Transaction> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.states.insert(id, TxnState::Active);
        Ok(Transaction { id, state: TxnState::Active })
    }

    pub fn commit(&self, txn: Transaction) -> Result<Transaction> {
        self.finish(txn, TxnState::Committed)
    }

    pub fn rollback(&self, txn: Transaction) -> Result<Transaction> {
        self.finish(txn, TxnState::RolledBack)
    }

    pub fn state_of(&self, txn_id: TxnId) -> Result<TxnState> {
        if txn_id == SYSTEM_TXN_ID {
            return Ok(TxnState::Committed);
        }

        Ok(self.states.get(&txn_id).map(|state| *state).unwrap_or(TxnState::Committed))
    }

    pub fn snapshot_states(&self) -> Result<HashMap<TxnId, TxnState>> {
        Ok(self.states.iter().map(|entry| (*entry.key(), *entry.value())).collect())
    }

    pub fn active_transaction_count(&self) -> Result<usize> {
        Ok(self.states.iter().filter(|entry| matches!(*entry.value(), TxnState::Active)).count())
    }

    pub fn oldest_active_txn_id(&self) -> Result<Option<TxnId>> {
        Ok(self
            .states
            .iter()
            .filter(|entry| matches!(*entry.value(), TxnState::Active))
            .map(|entry| *entry.key())
            .min())
    }

    pub fn compact_finished_states(&self) -> Result<usize> {
        let before = self.states.len();
        self.states.retain(|_, state| matches!(state, TxnState::Active));
        Ok(before - self.states.len())
    }

    fn finish(&self, txn: Transaction, state: TxnState) -> Result<Transaction> {
        self.states.insert(txn.id, state);
        Ok(Transaction { id: txn.id, state })
    }
}

#[cfg(test)]
mod tests {
    use super::{TransactionManager, TxnState};

    #[test]
    fn starts_and_commits() {
        let manager = TransactionManager::new();
        let txn = manager.begin().expect("begin");
        let committed = manager.commit(txn).expect("commit");
        assert_eq!(committed.state, TxnState::Committed);
        assert_eq!(manager.state_of(committed.id).expect("state"), TxnState::Committed);
    }

    #[test]
    fn marks_rollback_state() {
        let manager = TransactionManager::new();
        let txn = manager.begin().expect("begin");
        let rolled_back = manager.rollback(txn).expect("rollback");
        assert_eq!(rolled_back.state, TxnState::RolledBack);
        assert_eq!(manager.state_of(rolled_back.id).expect("state"), TxnState::RolledBack);
    }
}
