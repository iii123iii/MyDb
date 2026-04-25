impl DatabaseCoordinator {
    pub fn rebuild_all_indexes(&self) -> Result<IndexRebuildStats> {
        self.executor.rebuild_all_indexes()
    }

    pub fn load_or_rebuild_all_indexes(&self) -> Result<db_sql_executor::IndexRecoveryStats> {
        self.executor.load_or_rebuild_all_indexes()
    }

    pub fn index_recovery_stats(&self) -> Result<db_sql_executor::IndexRecoveryStats> {
        self.executor.index_recovery_stats()
    }

    pub fn checkpoint_dirty_indexes(&self) -> Result<db_sql_executor::IndexRecoveryStats> {
        self.executor.checkpoint_dirty_indexes()
    }

    pub fn run_checkpoint_once(
        &self,
        min_wal_bytes: u64,
        max_wal_bytes: u64,
    ) -> Result<CheckpointStats> {
        let Some(operation_log) = &self.operation_log else {
            return Ok(CheckpointStats::default());
        };
        if !self.rowstore.path_is_persistent() {
            return Ok(CheckpointStats::default());
        }
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?;
        let wal_bytes = operation_log.len_bytes()?;
        if wal_bytes < min_wal_bytes {
            let _ = self.checkpoint_dirty_indexes()?;
            return Ok(CheckpointStats {
                checkpoint_lsn: operation_log.current_lsn()?,
                before_bytes: wal_bytes,
                after_bytes: wal_bytes,
                retained_distributed_states: 0,
            });
        }
        if wal_bytes > max_wal_bytes {
            let _ = self.checkpoint_dirty_indexes()?;
            return Ok(CheckpointStats {
                checkpoint_lsn: operation_log.current_lsn()?,
                before_bytes: wal_bytes,
                after_bytes: wal_bytes,
                retained_distributed_states: 0,
            });
        }
        let stats = operation_log.checkpoint()?;
        let _ = self.checkpoint_dirty_indexes()?;
        Ok(stats)
    }

    pub fn run_vacuum_once(&self, min_dead_rows: usize) -> Result<MaintenanceStats> {
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?;
        let mut stats = MaintenanceStats::default();
        for table in self.catalog.table_names()? {
            let definition = self.catalog.get_table(&table)?;
            let vacuum = self.rowstore.vacuum_table(&definition, self.executor.transactions())?;
            if vacuum.removed_versions < min_dead_rows && vacuum.cleared_rolled_back_deletes == 0 {
                stats.vacuum.scanned_versions += vacuum.scanned_versions;
                stats.vacuum.removed_versions += vacuum.removed_versions;
                continue;
            }
            stats.vacuum.scanned_versions += vacuum.scanned_versions;
            stats.vacuum.removed_versions += vacuum.removed_versions;
            stats.vacuum.cleared_rolled_back_deletes += vacuum.cleared_rolled_back_deletes;
            let rebuild = self.executor.rebuild_indexes_for_table(&table)?;
            let _ = self.executor.checkpoint_dirty_indexes()?;
            stats.indexes_rebuilt += rebuild.indexes_rebuilt;
            stats.rows_indexed += rebuild.rows_indexed;
        }
        let _ = self.executor.transactions().compact_finished_states()?;
        Ok(stats)
    }

    pub fn run_maintenance_once(
        &self,
        min_wal_bytes: u64,
        max_wal_bytes: u64,
        min_dead_rows: usize,
    ) -> Result<MaintenanceStats> {
        let checkpoint = self.run_checkpoint_once(min_wal_bytes, max_wal_bytes)?;
        let mut stats = self.run_vacuum_once(min_dead_rows)?;
        stats.checkpoint = checkpoint;
        Ok(stats)
    }

    pub fn wal_bytes(&self) -> Result<u64> {
        self.operation_log
            .as_ref()
            .map(OperationLog::len_bytes)
            .transpose()
            .map(|value| value.unwrap_or(0))
    }

    fn recover(&self) -> Result<()> {
        let Some(operation_log) = &self.operation_log else {
            return Ok(());
        };

        if self.rowstore.path_is_persistent() {
            if let Some(page_dir) = &self.page_dir {
                recover_page_files(operation_log, page_dir)?;
            }
            return Ok(());
        }

        for sql in replayable_statements(operation_log)? {
            self.replay_sql(&sql)?;
        }
        Ok(())
    }

    fn reconcile_catalog_from_cluster(&self) -> Result<()> {
        if !self.catalog.table_names()?.is_empty() || self.cluster_nodes.is_empty() {
            return Ok(());
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            return Ok(());
        }

        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            let snapshot = match block_on_coordinator(self.fetch_remote_catalog_snapshot(*node_id))
            {
                Ok(snapshot) if !snapshot.is_empty() => snapshot,
                Ok(_) => continue,
                Err(_) => continue,
            };
            let tables = self.catalog.load_snapshot_bytes(&snapshot)?;
            for table in &tables {
                self.rowstore.create_table(table)?;
            }
            return Ok(());
        }
        Ok(())
    }

    fn recover_distributed_transactions(&self) -> Result<()> {
        let pending = self
            .load_distributed_txns()?
            .into_iter()
            .filter(|record| record.role == DistributedTxnRole::Coordinator && !record.completed)
            .collect::<Vec<_>>();
        for record in pending {
            self.finish_distributed_txn(record)?;
        }
        Ok(())
    }

    fn finish_distributed_txn(&self, mut record: DistributedTxnRecord) -> Result<()> {
        if !self.distributed_txn_is_applied(&record)? {
            let statement = parse_sql(&record.sql)?;
            let route = self.plan_route(&statement)?;
            let entry_id = next_identifier();
            record.statement_entry_id = Some(entry_id);
            self.upsert_distributed_txn(&record)?;
            let _ = self.execute_local_statement_with_route_flags(
                statement,
                &record.sql,
                true,
                route,
                false,
                Some(entry_id),
            )?;
        }
        if !record.local_applied {
            record.local_applied = true;
            self.upsert_distributed_txn(&record)?;
        }

        for node_id in record.remote_nodes.clone() {
            if record.remote_applied.contains(&node_id) {
                continue;
            }
            let _ = block_on_coordinator(self.execute_remote_sql_with_id(
                node_id,
                &record.sql,
                Some(record.distributed_id),
            ))?;
            record.remote_applied.push(node_id);
            self.upsert_distributed_txn(&record)?;
        }

        record.completed = true;
        self.upsert_distributed_txn(&record)
    }

}
