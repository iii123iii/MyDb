impl Catalog {
    pub fn create_table(&self, table: TableDefinition) -> Result<()> {
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if guard.contains_key(&table.name) {
            return Err(DbError::invalid_input(format!("table '{}' already exists", table.name)));
        }
        guard.insert(table.name.clone(), table);
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        self.persist_catalog(&guard, &indexes)?;
        Ok(())
    }

    pub fn create_index(&self, index: IndexDefinition) -> Result<()> {
        let tables =
            self.inner.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let table = tables
            .get(&index.table)
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{}'", index.table)))?;
        for key in index.column.split(',').map(str::trim) {
            let column =
                key.strip_prefix("lower(").and_then(|value| value.strip_suffix(')')).unwrap_or(key);
            if !table.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(column)) {
                return Err(DbError::invalid_input(format!(
                    "unknown index column '{}.{}'",
                    index.table, column
                )));
            }
        }
        let mut indexes =
            self.indexes.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if indexes.contains_key(&index.name) {
            return Err(DbError::invalid_input(format!("index '{}' already exists", index.name)));
        }
        indexes.insert(index.name.clone(), index);
        self.persist_catalog(&tables, &indexes)?;
        Ok(())
    }

    pub fn drop_table(&self, table_name: &str, if_exists: bool) -> Result<Vec<IndexDefinition>> {
        let mut tables =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if tables.remove(table_name).is_none() {
            if if_exists {
                return Ok(Vec::new());
            }
            return Err(DbError::invalid_input(format!("unknown table '{table_name}'")));
        }
        let mut indexes =
            self.indexes.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let dropped_indexes = indexes
            .values()
            .filter(|index| index.table.eq_ignore_ascii_case(table_name))
            .cloned()
            .collect::<Vec<_>>();
        indexes.retain(|_, index| !index.table.eq_ignore_ascii_case(table_name));
        self.persist_catalog(&tables, &indexes)?;
        Ok(dropped_indexes)
    }

    pub fn alter_table_add_column(
        &self,
        table_name: &str,
        column: db_types::ColumnSchema,
        default_value: Option<db_types::Value>,
    ) -> Result<TableDefinition> {
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let table = guard
            .get_mut(table_name)
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{table_name}'")))?;
        if table.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)) {
            return Err(DbError::invalid_input(format!(
                "column '{}.{}' already exists",
                table_name, column.name
            )));
        }
        table.columns.push(column);
        table.column_defaults.push(default_value);
        let updated = table.clone();
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        self.persist_catalog(&guard, &indexes)?;
        Ok(updated)
    }

    pub fn alter_table_drop_column(
        &self,
        table_name: &str,
        column_name: &str,
        if_exists: bool,
    ) -> Result<TableDefinition> {
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let table = guard
            .get_mut(table_name)
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{table_name}'")))?;
        let Some(index) = table
            .columns
            .iter()
            .position(|candidate| candidate.name.eq_ignore_ascii_case(column_name))
        else {
            if if_exists {
                return Ok(table.clone());
            }
            return Err(DbError::invalid_input(format!(
                "unknown column '{}.{}'",
                table_name, column_name
            )));
        };
        if table.primary_key.iter().any(|pk| pk.eq_ignore_ascii_case(column_name)) {
            return Err(DbError::invalid_input("cannot drop a primary-key column"));
        }
        let indexes =
            self.indexes.read().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        if indexes.values().any(|idx| {
            idx.table.eq_ignore_ascii_case(table_name)
                && idx.column.split(',').any(|key| {
                    let key = key.trim();
                    key.eq_ignore_ascii_case(column_name)
                        || key
                            .strip_prefix("lower(")
                            .and_then(|value| value.strip_suffix(')'))
                            .is_some_and(|key| key.eq_ignore_ascii_case(column_name))
                })
        }) {
            return Err(DbError::invalid_input("cannot drop a column referenced by an index"));
        }
        table.columns.remove(index);
        table.column_defaults.remove(index);
        let updated = table.clone();
        self.persist_catalog(&guard, &indexes)?;
        Ok(updated)
    }

    pub fn alter_table_rename_column(
        &self,
        table_name: &str,
        old_column: &str,
        new_column: &str,
    ) -> Result<TableDefinition> {
        let mut guard =
            self.inner.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        let table = guard
            .get_mut(table_name)
            .ok_or_else(|| DbError::invalid_input(format!("unknown table '{table_name}'")))?;
        if table.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(new_column)) {
            return Err(DbError::invalid_input(format!(
                "column '{}.{}' already exists",
                table_name, new_column
            )));
        }
        let column = table
            .columns
            .iter_mut()
            .find(|candidate| candidate.name.eq_ignore_ascii_case(old_column))
            .ok_or_else(|| {
                DbError::invalid_input(format!("unknown column '{}.{}'", table_name, old_column))
            })?;
        column.name = new_column.to_string();
        for pk in &mut table.primary_key {
            if pk.eq_ignore_ascii_case(old_column) {
                *pk = new_column.to_string();
            }
        }
        let updated = table.clone();
        let mut indexes =
            self.indexes.write().map_err(|_| DbError::invalid_state("catalog lock poisoned"))?;
        for index in indexes.values_mut().filter(|idx| idx.table.eq_ignore_ascii_case(table_name)) {
            let keys = index
                .column
                .split(',')
                .map(str::trim)
                .map(|key| {
                    if key.eq_ignore_ascii_case(old_column) {
                        new_column.to_string()
                    } else if key
                        .strip_prefix("lower(")
                        .and_then(|value| value.strip_suffix(')'))
                        .is_some_and(|key| key.eq_ignore_ascii_case(old_column))
                    {
                        format!("lower({new_column})")
                    } else {
                        key.to_string()
                    }
                })
                .collect::<Vec<_>>();
            index.column = keys.join(",");
        }
        self.persist_catalog(&guard, &indexes)?;
        Ok(updated)
    }
}
