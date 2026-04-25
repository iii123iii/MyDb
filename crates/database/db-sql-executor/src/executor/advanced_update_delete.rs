impl SqlExecutor {
    fn execute_ast_update(
        &self,
        update: &sqlparser::ast::Update,
        txn: Transaction,
    ) -> Result<ResultSet> {
        if update.from.is_some() || !update.table.joins.is_empty() {
            return Err(DbError::query("UPDATE FROM/JOIN is not supported"));
        }
        let table = table_factor_name_local(&update.table.relation)?;
        let definition = self.catalog.get_table(&table)?;
        let all_rows =
            self.rowstore.scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?;
        let columns = working_columns_for_table(&definition);
        let mut updates = Vec::new();
        for (row_id, row) in all_rows {
            if let Some(selection) = &update.selection
                && !self.eval_ast_bool(selection, &columns, &row, txn, None)?
            {
                continue;
            }
            let mut new_row = row.clone();
            for assignment in &update.assignments {
                let column = assignment_column_name(&assignment.target)?;
                let index = column_index(&definition, &column)?;
                new_row.values[index] =
                    self.eval_ast_expr(&assignment.value, &columns, &row, txn, None)?;
            }
            crate::helpers::validate_row_values(&definition, &new_row.values)?;
            updates.push((row_id, new_row));
        }
        if let Some(limit) = &update.limit {
            let limit = ast_usize(limit.clone())?;
            updates.truncate(limit);
        }
        self.validate_unique_update_batch(&definition, &updates, txn)?;
        self.mark_table_indexes_dirty(&definition)?;
        let replacements = self.rowstore.replace_rows_txn_detailed(
            &definition,
            txn,
            Some(&self.transactions),
            &updates,
        )?;
        for replacement in &replacements {
            self.remove_indexes_for_row(&definition, replacement.old_row_id, &replacement.old_row)?;
            self.insert_index_values(&definition, replacement.new_row_id, &replacement.new_row)?;
        }
        if let Some(items) = &update.returning {
            Ok(ResultSet {
                columns: self.returning_columns(&definition, items, txn)?,
                rows: replacements
                    .iter()
                    .map(|replacement| {
                        self.returning_row(&definition, &replacement.new_row, items, txn)
                    })
                    .collect::<Result<Vec<_>>>()?,
                affected_rows: replacements.len() as u64,
            })
        } else {
            Ok(ResultSet::empty(replacements.len() as u64))
        }
    }

    fn execute_ast_delete(
        &self,
        delete: &sqlparser::ast::Delete,
        txn: Transaction,
    ) -> Result<ResultSet> {
        if delete.using.is_some() || !delete.tables.is_empty() {
            return Err(DbError::query("advanced DELETE USING/multi-table is not supported"));
        }
        let table = delete.from.to_string().trim_start_matches("FROM ").trim().to_string();
        let definition = self.catalog.get_table(&table)?;
        let columns = working_columns_for_table(&definition);
        let mut rows =
            self.rowstore.scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?;
        if let Some(selection) = &delete.selection {
            rows = rows
                .into_iter()
                .filter_map(|(row_id, row)| {
                    match self.eval_ast_bool(selection, &columns, &row, txn, None) {
                        Ok(true) => Some(Ok((row_id, row))),
                        Ok(false) => None,
                        Err(error) => Some(Err(error)),
                    }
                })
                .collect::<Result<Vec<_>>>()?;
        }
        for order in delete.order_by.iter().rev() {
            let column = parse_column_reference(&order.expr)
                .ok_or_else(|| DbError::query("DELETE ORDER BY supports only columns"))?;
            let index = resolve_column_index_local(&columns, &column, "DELETE ORDER BY")?;
            let asc = order.options.asc.unwrap_or(true);
            let nulls_first = order.options.nulls_first;
            rows.sort_by(|(_, left), (_, right)| {
                let ordering = compare_sort_values_local(
                    &left.values[index],
                    &right.values[index],
                    nulls_first,
                );
                if asc { ordering } else { ordering.reverse() }
            });
        }
        if let Some(limit) = &delete.limit {
            rows.truncate(ast_usize(limit.clone())?);
        }
        let row_ids = rows.iter().map(|(row_id, _)| *row_id).collect::<Vec<_>>();
        self.mark_table_indexes_dirty(&definition)?;
        let affected_rows = self.rowstore.delete_row_ids_txn(
            &definition,
            txn,
            Some(&self.transactions),
            &row_ids,
        )?;
        if affected_rows > 0 {
            self.remove_indexes_for_rows(&definition, &rows)?;
            self.catalog.adjust_table_row_count(&definition.name, -(affected_rows as i64))?;
        }
        if let Some(items) = &delete.returning {
            Ok(ResultSet {
                columns: self.returning_columns(&definition, items, txn)?,
                rows: rows
                    .iter()
                    .map(|(_, row)| self.returning_row(&definition, row, items, txn))
                    .collect::<Result<Vec<_>>>()?,
                affected_rows,
            })
        } else {
            Ok(ResultSet::empty(affected_rows))
        }
    }

    fn returning_columns(
        &self,
        definition: &TableDefinition,
        items: &[SelectItem],
        txn: Transaction,
    ) -> Result<Vec<ColumnSchema>> {
        let working_set = WorkingSet {
            columns: working_columns_for_table(definition),
            rows: Vec::new(),
            multiple_sources: false,
        };
        if items.len() == 1 && matches!(items[0], SelectItem::Wildcard(_)) {
            return Ok(definition.columns.clone());
        }
        items.iter().map(|item| self.ast_projection_column(item, &working_set, None, txn)).collect()
    }

    fn returning_row(
        &self,
        definition: &TableDefinition,
        row: &Row,
        items: &[SelectItem],
        txn: Transaction,
    ) -> Result<Row> {
        if items.len() == 1 && matches!(items[0], SelectItem::Wildcard(_)) {
            return Ok(row.clone());
        }
        let working_set = WorkingSet {
            columns: working_columns_for_table(definition),
            rows: vec![row.clone()],
            multiple_sources: false,
        };
        let values = items
            .iter()
            .map(|item| self.eval_ast_projection(item, &working_set, row, txn, None))
            .collect::<Result<Vec<_>>>()?;
        Ok(Row { values })
    }

    fn find_unique_conflict(
        &self,
        definition: &TableDefinition,
        values: &[Value],
        txn: Transaction,
    ) -> Result<Option<u64>> {
        for index in self.catalog.indexes_for_table(&definition.name)? {
            if !index.unique {
                continue;
            }
            let value = index_value(definition, &Row { values: values.to_vec() }, &index.column)?;
            if matches!(value, Value::Null) {
                continue;
            }
            for (row_id, row) in
                self.rowstore.scan_txn_with_row_ids(definition, txn, Some(&self.transactions))?
            {
                if index_value(definition, &row, &index.column)? == value {
                    return Ok(Some(row_id));
                }
            }
        }
        Ok(None)
    }
}
