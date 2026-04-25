impl SqlExecutor {
    fn execute_ast_insert(
        &self,
        insert: &sqlparser::ast::Insert,
        txn: Transaction,
    ) -> Result<ResultSet> {
        let table = insert.table.to_string();
        let definition = self.catalog.get_table(&table)?;
        let source =
            insert.source.as_ref().ok_or_else(|| DbError::query("INSERT requires VALUES"))?;
        let rows = match source.body.as_ref() {
            SetExpr::Values(values) => values.rows.clone(),
            _ => return Err(DbError::query("INSERT supports VALUES for advanced forms")),
        };
        let columns = if insert.columns.is_empty() {
            None
        } else {
            Some(insert.columns.iter().map(|column| column.value.clone()).collect::<Vec<_>>())
        };
        let returning = insert.returning.as_ref();
        let mut returned = Vec::new();
        let mut affected_rows = 0;
        let mut inserted_rows = 0;
        for row_exprs in rows {
            let raw = row_exprs
                .iter()
                .map(|expr| self.eval_ast_expr(expr, &[], &Row { values: Vec::new() }, txn, None))
                .collect::<Result<Vec<_>>>()?;
            let values = normalize_insert_values(&definition, columns.as_deref(), raw)?;
            if let Some(conflict_row_id) = self.find_unique_conflict(&definition, &values, txn)?
                && let Some(on) = &insert.on
            {
                let existing = self
                    .rowstore
                    .scan_txn_by_row_ids(
                        &definition,
                        txn,
                        Some(&self.transactions),
                        &[conflict_row_id],
                    )?
                    .into_iter()
                    .next()
                    .map(|(_, row)| row)
                    .unwrap_or(Row { values: values.clone() });
                match on {
                    sqlparser::ast::OnInsert::OnConflict(conflict) => match &conflict.action {
                        sqlparser::ast::OnConflictAction::DoNothing => {
                            if let Some(items) = returning {
                                returned.push(self.returning_row(
                                    &definition,
                                    &existing,
                                    items,
                                    txn,
                                )?);
                            }
                            continue;
                        }
                        sqlparser::ast::OnConflictAction::DoUpdate(update) => {
                            let columns = working_columns_for_table(&definition);
                            if let Some(selection) = &update.selection
                                && !self.eval_ast_bool(selection, &columns, &existing, txn, None)?
                            {
                                continue;
                            }
                            let mut new_row = existing.clone();
                            for assignment in &update.assignments {
                                let column = assignment_column_name(&assignment.target)?;
                                let index = column_index(&definition, &column)?;
                                new_row.values[index] = self.eval_upsert_expr(
                                    &assignment.value,
                                    &definition,
                                    &existing,
                                    &values,
                                    txn,
                                )?;
                            }
                            crate::helpers::validate_row_values(&definition, &new_row.values)?;
                            self.validate_unique_constraints(
                                &definition,
                                Some(conflict_row_id),
                                &new_row.values,
                                txn,
                            )?;
                            self.mark_table_indexes_dirty(&definition)?;
                            let replacements = self.rowstore.replace_rows_txn_detailed(
                                &definition,
                                txn,
                                Some(&self.transactions),
                                &[(conflict_row_id, new_row)],
                            )?;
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
                                if let Some(items) = returning {
                                    returned.push(self.returning_row(
                                        &definition,
                                        &replacement.new_row,
                                        items,
                                        txn,
                                    )?);
                                }
                            }
                            affected_rows += replacements.len() as u64;
                            continue;
                        }
                    },
                    sqlparser::ast::OnInsert::DuplicateKeyUpdate(_) => {
                        return Err(DbError::query("ON DUPLICATE KEY UPDATE is not supported"));
                    }
                    _ => return Err(DbError::query("unsupported INSERT conflict clause")),
                }
            }
            self.validate_unique_constraints(&definition, None, &values, txn)?;
            self.mark_table_indexes_dirty(&definition)?;
            let row_id = self.rowstore.insert_txn(&definition, values.clone(), txn)?;
            self.insert_indexes(&definition, row_id, txn)?;
            affected_rows += 1;
            inserted_rows += 1;
            if let Some(items) = returning {
                returned.push(self.returning_row(&definition, &Row { values }, items, txn)?);
            }
        }
        if inserted_rows > 0 {
            self.catalog.adjust_table_row_count(&definition.name, inserted_rows as i64)?;
        }
        if let Some(items) = returning {
            Ok(ResultSet {
                columns: self.returning_columns(&definition, items, txn)?,
                rows: returned,
                affected_rows,
            })
        } else {
            Ok(ResultSet::empty(affected_rows))
        }
    }

    fn eval_upsert_expr(
        &self,
        expr: &AstExpr,
        definition: &TableDefinition,
        existing: &Row,
        excluded: &[Value],
        txn: Transaction,
    ) -> Result<Value> {
        if let AstExpr::CompoundIdentifier(parts) = expr
            && parts.len() == 2
            && parts[0].value.eq_ignore_ascii_case("excluded")
        {
            let index = column_index(definition, &parts[1].value)?;
            return Ok(excluded.get(index).cloned().unwrap_or(Value::Null));
        }
        self.eval_ast_expr(expr, &working_columns_for_table(definition), existing, txn, None)
    }
}
