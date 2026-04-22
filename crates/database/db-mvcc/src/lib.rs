use db_types::Row;

pub type TxnId = u64;
pub const SYSTEM_TXN_ID: TxnId = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxnState {
    Active,
    Committed,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VersionedRow {
    pub created_by: TxnId,
    pub deleted_by: Option<TxnId>,
    pub row: Row,
}

impl VersionedRow {
    pub fn is_visible_to(
        &self,
        reader_id: TxnId,
        mut state_of: impl FnMut(TxnId) -> TxnState,
    ) -> bool {
        if !txn_effect_is_visible(self.created_by, reader_id, &mut state_of) {
            return false;
        }

        match self.deleted_by {
            None => true,
            Some(deleted_by) if deleted_by == reader_id => false,
            Some(deleted_by) => !matches!(state_of(deleted_by), TxnState::Committed),
        }
    }
}

fn txn_effect_is_visible(
    writer_id: TxnId,
    reader_id: TxnId,
    state_of: &mut impl FnMut(TxnId) -> TxnState,
) -> bool {
    if writer_id == SYSTEM_TXN_ID {
        return true;
    }

    if writer_id == reader_id {
        return !matches!(state_of(writer_id), TxnState::RolledBack);
    }

    matches!(state_of(writer_id), TxnState::Committed)
}

#[cfg(test)]
mod tests {
    use super::{TxnState, VersionedRow};
    use db_types::{Row, Value};

    #[test]
    fn evaluates_visibility_from_transaction_state() {
        let row = VersionedRow {
            created_by: 2,
            deleted_by: Some(5),
            row: Row { values: vec![Value::Integer(1)] },
        };

        let states = |txn_id| match txn_id {
            2 => TxnState::Committed,
            5 => TxnState::Committed,
            _ => TxnState::Active,
        };

        assert!(!row.is_visible_to(1, states));
        assert!(!row.is_visible_to(4, states));
        assert!(!row.is_visible_to(5, states));
    }

    #[test]
    fn keeps_other_transactions_from_seeing_uncommitted_changes() {
        let row = VersionedRow {
            created_by: 7,
            deleted_by: None,
            row: Row { values: vec![Value::Integer(1)] },
        };

        assert!(row.is_visible_to(7, |_| TxnState::Active));
        assert!(!row.is_visible_to(8, |_| TxnState::Active));
        assert!(row.is_visible_to(8, |_| TxnState::Committed));
        assert!(!row.is_visible_to(8, |_| TxnState::RolledBack));
    }
}
