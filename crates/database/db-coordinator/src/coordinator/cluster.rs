impl DatabaseCoordinator {
    async fn execute_create_table_clusterwide(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        self.execute_durable_clusterwide_sql(statement, sql, persist).await
    }

    async fn try_execute_fanout_read(&self, statement: &Statement) -> Result<Option<ResultSet>> {
        let Statement::Select { source, projection, filter, group_by, order_by, limit, offset } =
            statement
        else {
            return Ok(None);
        };
        if !matches!(source.as_ref(), SelectSource::Table(_)) {
            return Ok(None);
        }
        if self.cluster_nodes.is_empty() || primary_filter_value(filter.as_ref()).is_some() {
            return Ok(None);
        }
        if !group_by.is_empty() && projection_has_aggregates(projection) {
            return Err(DbError::query(
                "distributed GROUP BY fan-out execution is not supported yet",
            ));
        }
        if projection_has_aggregates(projection) {
            return Ok(Some(self.execute_fanout_aggregate_read(statement).await?));
        }
        let unpaged_statement = select_without_pagination(statement)?;
        let unpaged_sql = render_select_without_pagination(statement)?;
        let local = self.execute_local_statement(unpaged_statement, &unpaged_sql, true)?;
        let mut remote_results = Vec::new();
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            remote_results.push(self.execute_remote_sql(*node_id, &unpaged_sql).await?);
        }
        Ok(Some(merge_fanout_results(
            projection,
            order_by,
            *limit,
            *offset,
            local,
            remote_results,
        )?))
    }

    async fn execute_fanout_aggregate_read(&self, statement: &Statement) -> Result<ResultSet> {
        let Statement::Select { source, projection, filter, group_by, .. } = statement else {
            return Err(DbError::query("fan-out aggregate execution requires a SELECT statement"));
        };
        if !group_by.is_empty() {
            return Err(DbError::query(
                "distributed GROUP BY fan-out execution is not supported yet",
            ));
        }
        let partial_sql = build_partial_aggregate_sql(source, projection, filter.as_ref())?;
        let local = self.execute_local_sql(&partial_sql)?;
        let mut remote_results = Vec::new();
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            remote_results.push(self.execute_remote_sql(*node_id, &partial_sql).await?);
        }
        merge_partial_aggregate_results(projection, local, remote_results)
    }

    async fn try_execute_clusterwide_write(
        &self,
        statement: &Statement,
        sql: &str,
        persist: bool,
    ) -> Result<Option<ResultSet>> {
        let should_broadcast = match statement {
            Statement::Update { filter, .. } | Statement::Delete { filter, .. } => {
                self.cluster_nodes.len() > 1 && primary_filter_value(filter.as_ref()).is_none()
            }
            _ => false,
        };
        if !should_broadcast {
            return Ok(None);
        }
        Ok(Some(self.execute_durable_clusterwide_sql(statement.clone(), sql, persist).await?))
    }

    async fn execute_durable_clusterwide_sql(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        let remote_nodes = self
            .cluster_nodes
            .keys()
            .copied()
            .filter(|node_id| *node_id != self.local_node_id)
            .collect::<Vec<_>>();

        self.prepare_clusterwide_sql(sql).await?;
        let mut record = DistributedTxnRecord {
            role: DistributedTxnRole::Coordinator,
            distributed_id: next_identifier(),
            sql: sql.to_string(),
            statement_entry_id: None,
            local_applied: false,
            remote_nodes,
            remote_applied: Vec::new(),
            completed: false,
        };
        self.upsert_distributed_txn(&record)?;

        let route = self.plan_route(&statement)?;
        let entry_id = if persist && statement.is_mutating() && self.operation_log.is_some() {
            Some(next_identifier())
        } else {
            None
        };
        record.statement_entry_id = entry_id;
        self.upsert_distributed_txn(&record)?;
        let should_replicate = persist && statement.is_mutating();
        let local = self.execute_local_statement_with_route_flags(
            statement,
            sql,
            persist,
            route.clone(),
            false,
            entry_id,
        )?;
        if should_replicate {
            self.record_replication(&route, sql).await?;
        }
        record.local_applied = true;
        self.upsert_distributed_txn(&record)?;

        let mut affected_rows = local.affected_rows;
        for node_id in record.remote_nodes.clone() {
            let remote =
                self.execute_remote_sql_with_id(node_id, sql, Some(record.distributed_id)).await?;
            affected_rows += remote.affected_rows;
            record.remote_applied.push(node_id);
            self.upsert_distributed_txn(&record)?;
        }

        record.completed = true;
        self.upsert_distributed_txn(&record)?;
        Ok(ResultSet::empty(affected_rows))
    }

    async fn execute_remote_sql(&self, node_id: u64, sql: &str) -> Result<ResultSet> {
        self.execute_remote_sql_with_id(node_id, sql, None).await
    }

    async fn execute_remote_sql_with_id(
        &self,
        node_id: u64,
        sql: &str,
        distributed_txn_id: Option<[u8; 16]>,
    ) -> Result<ResultSet> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let mut client = ClientCore::connect(&addr, &username, &password).await?;
        client.execute_internal_sql_with_id(sql, distributed_txn_id).await
    }

    async fn execute_remote_prepare_sql(&self, node_id: u64, sql: &str) -> Result<()> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let mut client = ClientCore::connect(&addr, &username, &password).await?;
        client.prepare_internal_sql(sql).await
    }

    async fn fetch_remote_catalog_snapshot(&self, node_id: u64) -> Result<Vec<u8>> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let mut client = ClientCore::connect(&addr, &username, &password).await?;
        client.fetch_catalog_snapshot().await
    }

    async fn execute_remote_replicate_log(
        &self,
        node_id: u64,
        table: &str,
        leader_id: u64,
        payload: Vec<u8>,
    ) -> Result<()> {
        let addr = self.cluster_nodes.get(&node_id).ok_or_else(|| {
            DbError::invalid_input(format!("no cluster address configured for node {node_id}"))
        })?;
        let addr = addr.clone();
        let username = self.auth_username.clone();
        let password = self.auth_password.clone();
        let mut client = ClientCore::connect(&addr, &username, &password).await?;
        client.replicate_log(table, leader_id, payload).await
    }

    async fn prepare_clusterwide_sql(&self, sql: &str) -> Result<()> {
        self.prepare_local_sql(sql)?;
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id {
                continue;
            }
            self.execute_remote_prepare_sql(*node_id, sql).await?;
        }
        Ok(())
    }

}
