impl DatabaseCoordinator {
    fn execute_admin_statement(&self, statement: &Statement) -> Result<Option<ResultSet>> {
        match statement {
            Statement::Checkpoint => Ok(Some(self.admin_checkpoint()?)),
            Statement::Vacuum => Ok(Some(self.admin_vacuum()?)),
            Statement::BackupStart { path } => Ok(Some(self.admin_backup_start(path.as_deref())?)),
            Statement::BackupStatus => Ok(Some(self.admin_backup_status()?)),
            Statement::BackupFinish => Ok(Some(self.single_text_row(
                "status",
                "no backup session is held open; BACKUP START creates a complete manifest snapshot",
            ))),
            Statement::ShowStorageStatus => Ok(Some(self.admin_storage_status()?)),
            Statement::ShowReplicationStatus => Ok(Some(self.admin_replication_status()?)),
            Statement::ShowCompatibility => Ok(Some(self.admin_compatibility()?)),
            _ => Ok(None),
        }
    }

    fn admin_checkpoint(&self) -> Result<ResultSet> {
        let max = u64::MAX;
        let stats = self.run_checkpoint_once(0, max)?;
        Ok(table_result(
            vec![
                ("checkpoint_lsn", ColumnType::BigInt),
                ("before_bytes", ColumnType::BigInt),
                ("after_bytes", ColumnType::BigInt),
                ("retained_distributed_states", ColumnType::BigInt),
            ],
            vec![vec![
                Value::BigInt(stats.checkpoint_lsn as i64),
                Value::BigInt(stats.before_bytes as i64),
                Value::BigInt(stats.after_bytes as i64),
                Value::BigInt(stats.retained_distributed_states as i64),
            ]],
        ))
    }

    fn admin_vacuum(&self) -> Result<ResultSet> {
        let stats = self.run_vacuum_once(0)?;
        Ok(table_result(
            vec![
                ("scanned_versions", ColumnType::BigInt),
                ("removed_versions", ColumnType::BigInt),
                ("cleared_rolled_back_deletes", ColumnType::BigInt),
                ("indexes_rebuilt", ColumnType::BigInt),
                ("rows_indexed", ColumnType::BigInt),
            ],
            vec![vec![
                Value::BigInt(stats.vacuum.scanned_versions as i64),
                Value::BigInt(stats.vacuum.removed_versions as i64),
                Value::BigInt(stats.vacuum.cleared_rolled_back_deletes as i64),
                Value::BigInt(stats.indexes_rebuilt as i64),
                Value::BigInt(stats.rows_indexed as i64),
            ]],
        ))
    }

    fn admin_backup_start(&self, requested_path: Option<&str>) -> Result<ResultSet> {
        let Some(data_dir) = self.data_dir() else {
            return Err(DbError::invalid_state("online backup requires persistent storage"));
        };
        let backup_dir = requested_path
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("backups").join(format!("backup-{}", timestamp_ms())));
        let _guard = self
            .state_lock
            .lock()
            .map_err(|_| DbError::invalid_state("maintenance lock poisoned"))?;
        let _ = self.checkpoint_dirty_indexes()?;
        fs::create_dir_all(&backup_dir)?;
        copy_if_exists(&data_dir.join("catalog.meta"), &backup_dir.join("catalog.meta"))?;
        copy_if_exists(&data_dir.join("operations.log"), &backup_dir.join("operations.log"))?;
        copy_dir_files(&data_dir.join("tables"), &backup_dir.join("tables"))?;
        copy_dir_files(&data_dir.join("indexes"), &backup_dir.join("indexes"))?;
        let manifest = format!(
            concat!(
                "format=backup-v{}\n",
                "storage_format={}\n",
                "wal_format={}\n",
                "index_format={}\n",
                "created_unix_ms={}\n",
                "source={}\n"
            ),
            BACKUP_FORMAT_VERSION,
            STORAGE_FORMAT_VERSION,
            WAL_FORMAT_VERSION,
            INDEX_FORMAT_VERSION,
            timestamp_ms(),
            data_dir.display()
        );
        fs::write(backup_dir.join("backup.manifest"), manifest)?;
        sync_directory(&backup_dir)?;
        db_observability::backup_finished();
        Ok(table_result(
            vec![("status", ColumnType::Text), ("path", ColumnType::Text)],
            vec![vec![
                Value::Text("complete".to_string()),
                Value::Text(backup_dir.display().to_string()),
            ]],
        ))
    }

    fn admin_backup_status(&self) -> Result<ResultSet> {
        Ok(self.single_text_row(
            "status",
            "idle; BACKUP START writes a complete backup directory and manifest synchronously",
        ))
    }

    fn admin_storage_status(&self) -> Result<ResultSet> {
        let wal_bytes = self
            .operation_log
            .as_ref()
            .map(OperationLog::len_bytes)
            .transpose()?
            .unwrap_or(0);
        let table_count = self.catalog.table_names()?.len();
        let index_count = self.catalog.indexes()?.len();
        let index_recovery = self.index_recovery_stats()?;
        Ok(table_result(
            vec![
                ("persistent", ColumnType::Boolean),
                ("wal_bytes", ColumnType::BigInt),
                ("table_count", ColumnType::BigInt),
                ("index_count", ColumnType::BigInt),
                ("storage_format", ColumnType::BigInt),
                ("wal_format", ColumnType::BigInt),
                ("index_format", ColumnType::BigInt),
                ("index_recovery_mode", ColumnType::Text),
                ("index_snapshots_loaded", ColumnType::BigInt),
                ("index_snapshots_persisted", ColumnType::BigInt),
                ("index_fallback_rebuilds", ColumnType::BigInt),
                ("index_dirty_marker_rebuilds", ColumnType::BigInt),
                ("index_checkpoints", ColumnType::BigInt),
                ("index_pending_dirty", ColumnType::BigInt),
                ("index_recovery_errors", ColumnType::BigInt),
                ("data_dir", ColumnType::Text),
            ],
            vec![vec![
                Value::Boolean(self.rowstore.path_is_persistent()),
                Value::BigInt(wal_bytes as i64),
                Value::BigInt(table_count as i64),
                Value::BigInt(index_count as i64),
                Value::BigInt(STORAGE_FORMAT_VERSION as i64),
                Value::BigInt(WAL_FORMAT_VERSION as i64),
                Value::BigInt(INDEX_FORMAT_VERSION as i64),
                Value::Text(index_recovery.mode),
                Value::BigInt(index_recovery.snapshots_loaded as i64),
                Value::BigInt(index_recovery.snapshots_persisted as i64),
                Value::BigInt(index_recovery.fallback_rebuilds as i64),
                Value::BigInt(index_recovery.dirty_marker_rebuilds as i64),
                Value::BigInt(index_recovery.index_checkpoints as i64),
                Value::BigInt(index_recovery.pending_dirty_indexes as i64),
                Value::BigInt(index_recovery.errors as i64),
                self.data_dir()
                    .map(|path| Value::Text(path.display().to_string()))
                    .unwrap_or(Value::Null),
            ]],
        ))
    }

    fn admin_replication_status(&self) -> Result<ResultSet> {
        let groups = self
            .replica_groups
            .lock()
            .map_err(|_| DbError::invalid_state("replica group lock poisoned"))?;
        let rows = groups
            .iter()
            .map(|(group_key, group)| {
                vec![
                    Value::Text(group_key.clone()),
                    Value::Text(if group.leader_id() == self.local_node_id {
                        "leader"
                    } else {
                        "follower"
                    }
                    .to_string()),
                    Value::BigInt(group.term() as i64),
                    Value::BigInt(group.leader_id() as i64),
                    Value::BigInt(group.healthy_replica_count() as i64),
                    Value::BigInt(group.quorum_size() as i64),
                    Value::BigInt(group.commit_index() as i64),
                    Value::BigInt(group.applied_index() as i64),
                    Value::BigInt(group.log_len() as i64),
                    Value::Text(if self.cluster_nodes.len() > 1 {
                        "experimental"
                    } else {
                        "local-only"
                    }
                    .to_string()),
                ]
            })
            .collect::<Vec<_>>();
        Ok(table_result(
            vec![
                ("group", ColumnType::Text),
                ("role", ColumnType::Text),
                ("term", ColumnType::BigInt),
                ("leader_id", ColumnType::BigInt),
                ("healthy_replicas", ColumnType::BigInt),
                ("quorum_size", ColumnType::BigInt),
                ("commit_index", ColumnType::BigInt),
                ("applied_index", ColumnType::BigInt),
                ("log_entries", ColumnType::BigInt),
                ("mode", ColumnType::Text),
            ],
            rows,
        ))
    }

    fn admin_compatibility(&self) -> Result<ResultSet> {
        Ok(table_result(
            vec![
                ("component", ColumnType::Text),
                ("version", ColumnType::BigInt),
                ("compatibility", ColumnType::Text),
            ],
            vec![
                vec![
                    Value::Text("storage".to_string()),
                    Value::BigInt(STORAGE_FORMAT_VERSION as i64),
                    Value::Text("development; no stable upgrade guarantee yet".to_string()),
                ],
                vec![
                    Value::Text("wal".to_string()),
                    Value::BigInt(WAL_FORMAT_VERSION as i64),
                    Value::Text("development; torn-tail tolerant".to_string()),
                ],
                vec![
                    Value::Text("index".to_string()),
                    Value::BigInt(INDEX_FORMAT_VERSION as i64),
                    Value::Text("development; persistent snapshots with fallback rebuild".to_string()),
                ],
                vec![
                    Value::Text("backup".to_string()),
                    Value::BigInt(BACKUP_FORMAT_VERSION as i64),
                    Value::Text("manifested directory snapshot".to_string()),
                ],
                vec![
                    Value::Text("wire".to_string()),
                    Value::BigInt(protocol_version_code() as i64),
                    Value::Text("strict major/minor match".to_string()),
                ],
            ],
        ))
    }

    fn single_text_row(&self, column: &str, value: &str) -> ResultSet {
        table_result(
            vec![(column, ColumnType::Text)],
            vec![vec![Value::Text(value.to_string())]],
        )
    }

    fn data_dir(&self) -> Option<PathBuf> {
        self.page_dir.as_ref().and_then(|path| path.parent().map(Path::to_path_buf))
    }
}

fn table_result(columns: Vec<(&str, ColumnType)>, rows: Vec<Vec<Value>>) -> ResultSet {
    ResultSet {
        columns: columns
            .into_iter()
            .map(|(name, column_type)| ColumnSchema {
                name: name.to_string(),
                column_type,
                nullable: true,
            })
            .collect(),
        rows: rows.into_iter().map(|values| Row { values }).collect(),
        affected_rows: 0,
    }
}

fn copy_if_exists(source: &Path, destination: &Path) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(source, destination)?;
    Ok(())
}

fn copy_dir_files(source: &Path, destination: &Path) -> Result<()> {
    if !source.exists() {
        return Ok(());
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), destination.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<()> {
    if let Ok(dir) = std::fs::OpenOptions::new().read(true).open(path) {
        dir.sync_data()?;
    }
    Ok(())
}

fn timestamp_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn protocol_version_code() -> u32 {
    (db_protocol::PROTOCOL_VERSION_MAJOR as u32) << 16 | db_protocol::PROTOCOL_VERSION_MINOR as u32
}
