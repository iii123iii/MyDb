impl SqlExecutor {
    pub fn new(catalog: Catalog, rowstore: RowStore) -> Self {
        Self::with_index_dir(catalog, rowstore, None)
    }

    pub fn with_persistent_indexes(
        catalog: Catalog,
        rowstore: RowStore,
        index_dir: impl Into<PathBuf>,
    ) -> Self {
        Self::with_index_dir(catalog, rowstore, Some(index_dir.into()))
    }

    fn with_index_dir(catalog: Catalog, rowstore: RowStore, index_dir: Option<PathBuf>) -> Self {
        Self {
            catalog,
            rowstore,
            indexes: Arc::new(RwLock::new(HashMap::new())),
            dirty_indexes: Arc::new(RwLock::new(HashSet::new())),
            transactions: Arc::new(TransactionManager::new()),
            index_dir: index_dir.map(Arc::new),
            index_recovery: Arc::new(RwLock::new(IndexRecoveryStats {
                format_version: INDEX_SNAPSHOT_FORMAT_VERSION,
                mode: "memory".to_string(),
                ..IndexRecoveryStats::default()
            })),
        }
    }

    pub fn transactions(&self) -> &TransactionManager {
        &self.transactions
    }

    pub fn execute(&self, statement: Statement) -> Result<ResultSet> {
        let plan = QueryPlanner::new(self.catalog.clone()).plan(statement)?;
        self.execute_plan(plan)
    }

    pub fn execute_plan(&self, plan: PhysicalPlan) -> Result<ResultSet> {
        let txn = self.transactions.begin()?;
        let result = self.execute_inner(plan, txn);
        match result {
            Ok(result) => {
                let _ = self.transactions.commit(txn)?;
                Ok(result)
            }
            Err(error) => {
                let _ = self.transactions.rollback(txn)?;
                Err(error)
            }
        }
    }

    fn execute_inner(&self, plan: PhysicalPlan, txn: Transaction) -> Result<ResultSet> {
        match plan {
            PhysicalPlan::CreateTable { name, columns, column_defaults, primary_key } => {
                let table = TableDefinition {
                    name: name.clone(),
                    columns,
                    column_defaults,
                    primary_key: primary_key.clone(),
                };
                self.catalog.create_table(table.clone())?;
                self.rowstore.create_table(&table)?;
                for column in primary_key {
                    let index = IndexDefinition {
                        name: format!("pk_{}_{}", name, column),
                        table: name.clone(),
                        column,
                        unique: true,
                        kind: IndexKind::PrimaryKey,
                    };
                    self.catalog.create_index(index.clone())?;
                    self.rebuild_index(&index, txn)?;
                }
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::CreateIndex { name, table, column, unique, .. } => {
                let index =
                    IndexDefinition { name, table, column, unique, kind: IndexKind::Secondary };
                self.catalog.create_index(index.clone())?;
                self.rebuild_index(&index, txn)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::DropTable { name, if_exists } => {
                let dropped_indexes = self.catalog.drop_table(&name, if_exists)?;
                self.rowstore.drop_table(&name)?;
                self.remove_loaded_indexes(&dropped_indexes)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::AlterTableAddColumn { table, column, default_value } => {
                if !column.nullable && default_value.is_none() {
                    return Err(DbError::invalid_input(
                        "ALTER TABLE ADD COLUMN requires a DEFAULT for NOT NULL columns",
                    ));
                }
                let old_definition = self.catalog.get_table(&table)?;
                let fill_value = default_value.clone().unwrap_or(db_types::Value::Null);
                let updated = self.catalog.alter_table_add_column(&table, column, default_value)?;
                self.mark_table_indexes_dirty(&updated)?;
                self.rowstore.add_column_txn(&old_definition, &updated, fill_value, txn)?;
                self.rebuild_table_indexes(&updated, txn)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::AlterTableDropColumn { table, column, if_exists } => {
                let old_definition = self.catalog.get_table(&table)?;
                let Some(column_index) = old_definition
                    .columns
                    .iter()
                    .position(|candidate| candidate.name.eq_ignore_ascii_case(&column))
                else {
                    let _ = self.catalog.alter_table_drop_column(&table, &column, if_exists)?;
                    return Ok(ResultSet::empty(0));
                };
                let updated = self.catalog.alter_table_drop_column(&table, &column, if_exists)?;
                self.mark_table_indexes_dirty(&old_definition)?;
                self.rowstore.drop_column_txn(&old_definition, column_index, txn)?;
                self.rebuild_table_indexes(&updated, txn)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::AlterTableRenameColumn { table, old_column, new_column } => {
                let updated =
                    self.catalog.alter_table_rename_column(&table, &old_column, &new_column)?;
                self.mark_table_indexes_dirty(&updated)?;
                self.rebuild_table_indexes(&updated, txn)?;
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::Insert { table, columns, values } => {
                let definition = self.catalog.get_table(&table)?;
                let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                self.validate_unique_constraints(&definition, None, &values, txn)?;
                self.mark_table_indexes_dirty(&definition)?;
                let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                self.insert_indexes(&definition, row_id, txn)?;
                self.catalog.adjust_table_row_count(&definition.name, 1)?;
                Ok(ResultSet::empty(1))
            }
            PhysicalPlan::InsertRows { table, columns, rows } => {
                let definition = self.catalog.get_table(&table)?;
                let mut affected_rows = 0;
                for values in rows {
                    let values = normalize_insert_values(&definition, columns.as_deref(), values)?;
                    self.validate_unique_constraints(&definition, None, &values, txn)?;
                    self.mark_table_indexes_dirty(&definition)?;
                    let row_id = self.rowstore.insert_txn(&definition, values, txn)?;
                    self.insert_indexes(&definition, row_id, txn)?;
                    self.catalog.adjust_table_row_count(&definition.name, 1)?;
                    affected_rows += 1;
                }
                Ok(ResultSet::empty(affected_rows))
            }
            PhysicalPlan::Select {
                source,
                projection,
                filter,
                group_by,
                order_by,
                limit,
                offset,
            } => self.execute_select(
                SelectPlan {
                    source: *source,
                    projection,
                    filter,
                    group_by,
                    order_by,
                    limit,
                    offset,
                },
                txn,
            ),
            PhysicalPlan::Update { table, assignments, access, residual_filter } => {
                let definition = self.catalog.get_table(&table)?;
                let visible_rows =
                    self.plan_rows(&definition, txn, &access, residual_filter.as_ref())?;
                let updates = visible_rows
                    .into_iter()
                    .map(|(row_id, row)| {
                        Ok((row_id, apply_assignments(&definition, row, &assignments)?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.validate_unique_update_batch(&definition, &updates, txn)?;
                self.mark_table_indexes_dirty(&definition)?;
                let replacements = self.rowstore.replace_rows_txn_detailed(
                    &definition,
                    txn,
                    Some(&self.transactions),
                    &updates,
                )?;
                let affected_rows = replacements.len() as u64;

                for replacement in &replacements {
                    self.remove_indexes_for_row(
                        &definition,
                        replacement.old_row_id,
                        &replacement.old_row,
                    )?;
                    self.insert_index_values(
                        &definition,
                        replacement.new_row_id,
                        &replacement.new_row,
                    )?;
                }

                Ok(ResultSet::empty(affected_rows))
            }
            PhysicalPlan::Delete { table, access, residual_filter } => {
                let definition = self.catalog.get_table(&table)?;
                let removed_rows =
                    match (&access, residual_filter.as_ref()) {
                        (TableAccess::FullScan { .. }, None) => self
                            .rowstore
                            .scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?,
                        (_, Some(filter)) => self.plan_rows(
                            &definition,
                            txn,
                            &TableAccess::FullScan {
                                table: table.clone(),
                                estimate: db_planner::PlanEstimate::new(0, 0.0),
                            },
                            Some(filter),
                        )?,
                        (access, None) => self.plan_rows(&definition, txn, access, None)?,
                    };
                let affected_rows = match (access, residual_filter.as_ref()) {
                    (_, Some(_filter)) => {
                        self.mark_table_indexes_dirty(&definition)?;
                        let row_ids =
                            removed_rows.iter().map(|(row_id, _)| *row_id).collect::<Vec<_>>();
                        self.rowstore.delete_row_ids_txn(
                            &definition,
                            txn,
                            Some(&self.transactions),
                            &row_ids,
                        )?
                    }
                    (access, None) => match &access {
                        TableAccess::FullScan { .. } => {
                            self.mark_table_indexes_dirty(&definition)?;
                            self.rowstore.delete_all_txn(
                                &definition,
                                txn,
                                Some(&self.transactions),
                            )?
                        }
                        _ => {
                            self.mark_table_indexes_dirty(&definition)?;
                            let row_ids =
                                removed_rows.iter().map(|(row_id, _)| *row_id).collect::<Vec<_>>();
                            self.rowstore.delete_row_ids_txn(
                                &definition,
                                txn,
                                Some(&self.transactions),
                                &row_ids,
                            )?
                        }
                    },
                };

                if affected_rows > 0 {
                    self.remove_indexes_for_rows(&definition, &removed_rows)?;
                    self.catalog
                        .adjust_table_row_count(&definition.name, -(affected_rows as i64))?;
                }

                Ok(ResultSet::empty(affected_rows))
            }
            PhysicalPlan::Analyze { table } => self.analyze(table.as_deref(), txn),
            PhysicalPlan::Begin | PhysicalPlan::Commit | PhysicalPlan::Rollback => {
                Ok(ResultSet::empty(0))
            }
            PhysicalPlan::Explain { analyze, query_plan, plan } => {
                self.explain_plan(*plan, analyze, query_plan, txn)
            }
            PhysicalPlan::ShowTables => self.show_tables(),
            PhysicalPlan::ShowSchema { table } => self.show_schema(&table),
            PhysicalPlan::ShowIndexes { table } => self.show_indexes(table.as_deref()),
            PhysicalPlan::Checkpoint
            | PhysicalPlan::Vacuum
            | PhysicalPlan::BackupStart { .. }
            | PhysicalPlan::BackupStatus
            | PhysicalPlan::BackupFinish
            | PhysicalPlan::ShowStorageStatus
            | PhysicalPlan::ShowReplicationStatus
            | PhysicalPlan::ShowCompatibility => Err(DbError::query(
                "administrative statement must execute through the database coordinator",
            )),
            PhysicalPlan::AdvancedQuery(query) => self.execute_ast_query(&query, txn),
            PhysicalPlan::AdvancedInsert(insert) => self.execute_ast_insert(&insert, txn),
            PhysicalPlan::AdvancedUpdate(update) => self.execute_ast_update(&update, txn),
            PhysicalPlan::AdvancedDelete(delete) => self.execute_ast_delete(&delete, txn),
        }
    }
}
