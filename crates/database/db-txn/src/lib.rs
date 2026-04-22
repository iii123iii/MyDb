use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use db_common::{DbError, Result};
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
    states: Arc<Mutex<HashMap<TxnId, TxnState>>>,
}

impl TransactionManager {
    pub fn new() -> Self {
        Self { next_id: AtomicU64::new(1), states: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub fn begin(&self) -> Result<Transaction> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        states.insert(id, TxnState::Active);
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

        let states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        Ok(states.get(&txn_id).copied().unwrap_or(TxnState::Committed))
    }

    pub fn snapshot_states(&self) -> Result<HashMap<TxnId, TxnState>> {
        let states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        Ok(states.clone())
    }

    pub fn active_transaction_count(&self) -> Result<usize> {
        let states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        Ok(states.values().filter(|state| matches!(state, TxnState::Active)).count())
    }

    pub fn oldest_active_txn_id(&self) -> Result<Option<TxnId>> {
        let states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        Ok(states
            .iter()
            .filter(|(_, state)| matches!(state, TxnState::Active))
            .map(|(txn_id, _)| *txn_id)
            .min())
    }

    pub fn compact_finished_states(&self) -> Result<usize> {
        let mut states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        let before = states.len();
        states.retain(|_, state| matches!(state, TxnState::Active));
        Ok(before - states.len())
    }

    fn finish(&self, txn: Transaction, state: TxnState) -> Result<Transaction> {
        let mut states = self
            .states
            .lock()
            .map_err(|_| DbError::invalid_state("transaction manager lock poisoned"))?;
        states.insert(txn.id, state);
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
