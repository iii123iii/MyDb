impl DatabaseCoordinator {
    fn load_distributed_txns(&self) -> Result<Vec<DistributedTxnRecord>> {
        if let Some(operation_log) = &self.operation_log {
            return Ok(operation_log
                .load_distributed_txn_states()?
                .into_iter()
                .map(DistributedTxnRecord::from_wal_state)
                .collect());
        }
        let Some(path) = &self.distributed_txn_path else {
            return Ok(Vec::new());
        };
        if !path.exists() {
            return Ok(Vec::new());
        }
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("distributed transaction state lock poisoned"))?;
        decode_distributed_txns(&fs::read(path)?)
    }

    fn upsert_distributed_txn(&self, record: &DistributedTxnRecord) -> Result<()> {
        if let Some(operation_log) = &self.operation_log {
            return operation_log.append_distributed_txn_state(&record.to_wal_state());
        }
        let Some(path) = &self.distributed_txn_path else {
            return Ok(());
        };
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("distributed transaction state lock poisoned"))?;
        let mut records =
            if path.exists() { decode_distributed_txns(&fs::read(path)?)? } else { Vec::new() };
        if let Some(existing) =
            records.iter_mut().find(|existing| existing.distributed_id == record.distributed_id)
        {
            *existing = record.clone();
        } else {
            records.push(record.clone());
        }
        fs::write(path, encode_distributed_txns(&records)?)?;
        Ok(())
    }

    fn load_distributed_txn(&self, txn_id: [u8; 16]) -> Result<Option<DistributedTxnRecord>> {
        Ok(self.load_distributed_txns()?.into_iter().find(|record| record.distributed_id == txn_id))
    }

    fn distributed_txn_is_applied(&self, record: &DistributedTxnRecord) -> Result<bool> {
        if record.local_applied {
            return Ok(true);
        }
        let Some(operation_log) = &self.operation_log else {
            return Ok(false);
        };
        match record.statement_entry_id {
            Some(entry_id) => operation_log.has_committed_entry(entry_id),
            None => Ok(false),
        }
    }

}
