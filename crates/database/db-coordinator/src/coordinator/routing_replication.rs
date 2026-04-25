impl DatabaseCoordinator {
    fn validate_statement(&self, statement: &Statement) -> Result<()> {
        match statement {
            Statement::CreateTable { name, .. } => {
                if self.catalog.get_table(name).is_ok() {
                    return Err(DbError::invalid_input(format!("table '{name}' already exists")));
                }
                Ok(())
            }
            Statement::CreateIndex { name, table, column, .. } => {
                let definition = self.catalog.get_table(table)?;
                if self.catalog.get_index(name).is_ok() {
                    return Err(DbError::invalid_input(format!("index '{name}' already exists")));
                }
                for key in column.split(',').map(str::trim) {
                    let key = key
                        .strip_prefix("lower(")
                        .and_then(|value| value.strip_suffix(')'))
                        .unwrap_or(key);
                    if !definition
                        .columns
                        .iter()
                        .any(|candidate| candidate.name.eq_ignore_ascii_case(key))
                    {
                        return Err(DbError::invalid_input(format!(
                            "unknown index column '{table}.{key}'"
                        )));
                    }
                }
                Ok(())
            }
            Statement::DropTable { name, if_exists } => {
                if !if_exists {
                    let _ = self.catalog.get_table(name)?;
                }
                Ok(())
            }
            Statement::Insert { table, .. }
            | Statement::InsertRows { table, .. }
            | Statement::AlterTableAddColumn { table, .. }
            | Statement::AlterTableDropColumn { table, .. }
            | Statement::AlterTableRenameColumn { table, .. }
            | Statement::Update { table, .. }
            | Statement::Delete { table, .. } => {
                let _ = self.catalog.get_table(table)?;
                Ok(())
            }
            Statement::Select { source, .. } => match source.as_ref() {
                SelectSource::Table(table) => {
                    let _ = self.catalog.get_table(&table.name)?;
                    Ok(())
                }
                SelectSource::InnerJoin { left, right, .. } => {
                    let _ = self.catalog.get_table(&left.name)?;
                    let _ = self.catalog.get_table(&right.name)?;
                    Ok(())
                }
            },
            Statement::Begin | Statement::Commit | Statement::Rollback => Ok(()),
            Statement::Explain { statement, .. } => self.validate_statement(statement),
            Statement::ShowTables | Statement::ShowIndexes { table: None } => Ok(()),
            Statement::ShowSchema { table } | Statement::ShowIndexes { table: Some(table) } => {
                let _ = self.catalog.get_table(table)?;
                Ok(())
            }
            Statement::Analyze { table: Some(table) } => {
                let _ = self.catalog.get_table(table)?;
                Ok(())
            }
            Statement::Analyze { table: None } => Ok(()),
            Statement::Checkpoint
            | Statement::Vacuum
            | Statement::BackupStart { .. }
            | Statement::BackupStatus
            | Statement::BackupFinish
            | Statement::ShowStorageStatus
            | Statement::ShowReplicationStatus
            | Statement::ShowCompatibility => Ok(()),
            Statement::AdvancedQuery(_)
            | Statement::AdvancedInsert(_)
            | Statement::AdvancedUpdate(_)
            | Statement::AdvancedDelete(_) => Ok(()),
        }
    }

    fn plan_route(&self, statement: &Statement) -> Result<ExecutionRoute> {
        let table = statement_table(statement).map(str::to_string);
        let target = table.as_ref().map(|table| {
            let routing_key = routing_key(table, statement);
            self.shard_map.assign(&routing_key)
        });
        let replication = match (&table, &target, statement.is_mutating()) {
            (Some(table), Some(target), true) => {
                Some(self.replication_route(table, target.node_id)?)
            }
            _ => None,
        };
        Ok(ExecutionRoute { table, target, replication })
    }

    fn replication_route(&self, table: &str, leader_id: u64) -> Result<ReplicationRoute> {
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        Ok(ReplicationRoute {
            leader_id: group.leader_id(),
            healthy_replicas: group.healthy_replica_count(),
            quorum_size: group.quorum_size(),
            replica_count: group.replicas().len(),
        })
    }

    fn ensure_replica_quorum(&self, route: &ExecutionRoute) -> Result<()> {
        let (Some(table), Some(replication)) = (route.table.as_deref(), route.replication.as_ref())
        else {
            return Ok(());
        };
        let key = replica_group_key(table, replication.leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(replication.leader_id, DEFAULT_REPLICA_COUNT));
        group.ensure_quorum()
    }

    async fn record_replication(&self, route: &ExecutionRoute, sql: &str) -> Result<()> {
        let (Some(table), Some(replication)) = (route.table.as_deref(), route.replication.as_ref())
        else {
            return Ok(());
        };
        self.append_replication_log(table, replication.leader_id, sql.as_bytes().to_vec())?;
        for node_id in self.cluster_nodes.keys() {
            if *node_id == self.local_node_id || *node_id == replication.leader_id {
                continue;
            }
            self.execute_remote_replicate_log(
                *node_id,
                table,
                replication.leader_id,
                sql.as_bytes().to_vec(),
            )
            .await?;
        }
        Ok(())
    }

    fn append_replication_log(&self, table: &str, leader_id: u64, payload: Vec<u8>) -> Result<()> {
        self.append_replication_record(table, leader_id, &payload)?;
        let key = replica_group_key(table, leader_id);
        let mut groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let group = groups
            .entry(key)
            .or_insert_with(|| ReplicaGroup::new(leader_id, DEFAULT_REPLICA_COUNT));
        let _ = group.append(payload)?;
        Ok(())
    }

    fn append_replication_record(&self, table: &str, leader_id: u64, payload: &[u8]) -> Result<()> {
        let Some(path) = &self.replica_log_path else {
            return Ok(());
        };
        let mut out = Vec::new();
        write_string(&mut out, table)?;
        out.extend_from_slice(&leader_id.to_be_bytes());
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .map_err(|_| DbError::invalid_input("replication payload too large"))?
                .to_be_bytes(),
        );
        out.extend_from_slice(payload);

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(
            &u32::try_from(out.len())
                .map_err(|_| DbError::invalid_input("replication record too large"))?
                .to_be_bytes(),
        )?;
        file.write_all(&out)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }

    fn restore_replica_groups(&self) -> Result<()> {
        let Some(path) = &self.replica_log_path else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let bytes = fs::read(path)?;
        for record in decode_replication_records(&bytes)? {
            let key = replica_group_key(&record.table, record.leader_id);
            let mut groups = self
                .replica_groups
                .lock()
                .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
            let group = groups
                .entry(key)
                .or_insert_with(|| ReplicaGroup::new(record.leader_id, DEFAULT_REPLICA_COUNT));
            let _ = group.append_remote(record.payload);
        }
        Ok(())
    }

    fn record_route(&self, route: ExecutionRoute) -> Result<()> {
        let mut last_route = self
            .last_route
            .write()
            .map_err(|_| DbError::invalid_state("execution route lock poisoned"))?;
        *last_route = Some(route);
        Ok(())
    }
}
