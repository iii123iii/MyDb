impl DatabaseCoordinator {
    async fn execute_statement(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        if let Some(result) = self.execute_admin_statement(&statement)? {
            return Ok(result);
        }
        if let Statement::CreateTable { .. }
        | Statement::CreateIndex { .. }
        | Statement::DropTable { .. } = &statement
        {
            return self.execute_create_table_clusterwide(statement, sql, persist).await;
        }
        if self.cluster_nodes.len() > 1
            && matches!(
                &statement,
                Statement::Select { source, .. } if matches!(source.as_ref(), SelectSource::InnerJoin { .. })
            )
        {
            return Err(DbError::query("distributed INNER JOIN execution is not supported yet"));
        }
        if let Some(fanout_result) = self.try_execute_fanout_read(&statement).await? {
            return Ok(fanout_result);
        }
        if let Some(cluster_result) =
            self.try_execute_clusterwide_write(&statement, sql, persist).await?
        {
            return Ok(cluster_result);
        }
        let route = self.plan_route(&statement)?;
        if let Some(target) = &route.target
            && target.node_id != self.local_node_id
        {
            let result = self.execute_remote_sql(target.node_id, sql).await?;
            self.record_route(route)?;
            return Ok(result);
        }
        self.execute_local_statement_with_route_async(statement, sql, persist, route).await
    }

    fn execute_local_statement(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
    ) -> Result<ResultSet> {
        let route = self.plan_route(&statement)?;
        self.execute_local_statement_with_route_flags(statement, sql, persist, route, true, None)
    }

    async fn execute_local_statement_with_route_async(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
        route: ExecutionRoute,
    ) -> Result<ResultSet> {
        let should_replicate = persist && statement.is_mutating();
        let result = self.execute_local_statement_with_route_flags(
            statement,
            sql,
            persist,
            route.clone(),
            false,
            None,
        )?;
        if should_replicate {
            self.record_replication(&route, sql).await?;
        }
        Ok(result)
    }

    fn execute_local_statement_with_route_flags(
        &self,
        statement: Statement,
        sql: &str,
        persist: bool,
        route: ExecutionRoute,
        replicate_remote_log: bool,
        entry_id_override: Option<LogEntryId>,
    ) -> Result<ResultSet> {
        let is_mutating = statement.is_mutating();
        let _maintenance_guard = if persist && is_mutating {
            Some(
                self.state_lock
                    .lock()
                    .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?,
            )
        } else {
            None
        };
        let mut pending_entry = None;
        let mut before_pages = None;
        if persist && is_mutating {
            self.ensure_replica_quorum(&route)?;
        }
        if persist
            && is_mutating
            && let Some(operation_log) = &self.operation_log
        {
            let entry_id = entry_id_override.unwrap_or_else(next_identifier);
            operation_log.begin_statement_with_id(entry_id, sql)?;
            if let Some(page_dir) = &self.page_dir {
                let snapshot = snapshot_page_directory(page_dir)?;
                append_before_images(operation_log, entry_id, &snapshot)?;
                before_pages = Some(snapshot);
            }
            pending_entry = Some(entry_id);
        }
        let plan = QueryPlanner::new(self.catalog.clone()).plan(statement)?;
        let result = self.executor.execute_plan(plan)?;
        self.record_route(route.clone())?;
        if persist && is_mutating && replicate_remote_log {
            block_on_coordinator(self.record_replication(&route, sql))?;
        }
        if let Some(entry_id) = pending_entry
            && let Some(operation_log) = &self.operation_log
        {
            if let (Some(page_dir), Some(before_pages)) = (&self.page_dir, before_pages.as_ref()) {
                let after_pages = snapshot_page_directory(page_dir)?;
                append_changed_after_images(operation_log, entry_id, before_pages, &after_pages)?;
            }
            operation_log.commit_statement(entry_id)?;
        }
        Ok(result)
    }

}
