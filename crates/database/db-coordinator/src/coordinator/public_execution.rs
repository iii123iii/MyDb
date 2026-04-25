impl DatabaseCoordinator {
    pub fn execute_sql(&self, sql: &str) -> Result<ResultSet> {
        block_on_coordinator(self.execute_sql_async(sql))
    }

    pub async fn execute_sql_async(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_statement(statement, sql, true).await
    }

    pub fn execute_sql_batch(&self, sql: &str) -> Result<Vec<ResultSet>> {
        block_on_coordinator(self.execute_sql_batch_async(sql))
    }

    pub async fn execute_sql_batch_async(&self, sql: &str) -> Result<Vec<ResultSet>> {
        let script = db_sql_parser::parse_sql_script(sql)?;
        let mut results = Vec::with_capacity(script.statements.len());
        for statement in script.statements {
            results.push(
                self.execute_statement(statement.statement, &statement.original_sql, true).await?,
            );
        }
        Ok(results)
    }

    pub fn replay_sql(&self, sql: &str) -> Result<ResultSet> {
        block_on_coordinator(self.replay_sql_async(sql))
    }

    pub async fn replay_sql_async(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_statement(statement, sql, false).await
    }

    pub fn execute_local_sql(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        self.execute_local_statement(statement, sql, true)
    }

    pub async fn execute_local_sql_async(&self, sql: &str) -> Result<ResultSet> {
        let statement = parse_sql(sql)?;
        let route = self.plan_route(&statement)?;
        self.execute_local_statement_with_route_async(statement, sql, true, route).await
    }

    pub fn prepare_local_sql(&self, sql: &str) -> Result<()> {
        let statement = parse_sql(sql)?;
        self.validate_statement(&statement)
    }

    pub async fn prepare_local_sql_async(&self, sql: &str) -> Result<()> {
        self.prepare_local_sql(sql)
    }

    pub fn validate_prepared_statement(&self, statement: &Statement) -> Result<()> {
        self.validate_statement(statement)
    }

    pub async fn execute_prepared_statement_async(
        &self,
        statement: Statement,
        original_sql: &str,
    ) -> Result<ResultSet> {
        self.execute_statement(statement, original_sql, true).await
    }

    pub fn catalog_snapshot(&self) -> Result<Vec<u8>> {
        self.catalog.snapshot_bytes()
    }

    pub fn execute_local_sql_with_distributed_id(
        &self,
        sql: &str,
        distributed_txn_id: [u8; 16],
    ) -> Result<ResultSet> {
        block_on_coordinator(
            self.execute_local_sql_with_distributed_id_async(sql, distributed_txn_id),
        )
    }

    pub async fn execute_local_sql_with_distributed_id_async(
        &self,
        sql: &str,
        distributed_txn_id: [u8; 16],
    ) -> Result<ResultSet> {
        let mut record = self
            .load_distributed_txn(distributed_txn_id)?
            .filter(|record| record.role == DistributedTxnRole::Participant)
            .unwrap_or_else(|| DistributedTxnRecord {
                role: DistributedTxnRole::Participant,
                distributed_id: distributed_txn_id,
                sql: sql.to_string(),
                statement_entry_id: None,
                local_applied: false,
                remote_nodes: Vec::new(),
                remote_applied: Vec::new(),
                completed: false,
            });
        if self.distributed_txn_is_applied(&record)? {
            if !record.local_applied || !record.completed {
                record.local_applied = true;
                record.completed = true;
                self.upsert_distributed_txn(&record)?;
            }
            return Ok(ResultSet::empty(0));
        }
        let statement = parse_sql(sql)?;
        let route = self.plan_route(&statement)?;
        let entry_id = next_identifier();
        record.sql = sql.to_string();
        record.statement_entry_id = Some(entry_id);
        record.local_applied = false;
        record.completed = false;
        self.upsert_distributed_txn(&record)?;
        let result = self.execute_local_statement_with_route_flags(
            statement,
            sql,
            true,
            route,
            false,
            Some(entry_id),
        )?;
        record.local_applied = true;
        record.completed = true;
        self.upsert_distributed_txn(&record)?;
        Ok(result)
    }

    pub fn apply_remote_replication(
        &self,
        table: &str,
        leader_id: u64,
        payload: Vec<u8>,
    ) -> Result<()> {
        self.append_replication_record(table, leader_id, &payload)?;
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        let _ = group.append_remote(payload);
        Ok(())
    }

    pub fn replica_log_len(&self, table: &str, leader_id: u64) -> Result<usize> {
        let key = replica_group_key(table, leader_id);
        let groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        Ok(groups.get(&key).map(|group| group.log_len()).unwrap_or(0))
    }

    pub fn last_execution_route(&self) -> Result<Option<ExecutionRoute>> {
        self.last_route
            .read()
            .map(|route| route.clone())
            .map_err(|_| DbError::invalid_state("execution route lock poisoned"))
    }

}
