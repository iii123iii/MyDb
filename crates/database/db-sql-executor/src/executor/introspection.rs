impl SqlExecutor {
    fn explain_plan(
        &self,
        plan: PhysicalPlan,
        analyze: bool,
        query_plan: bool,
        txn: Transaction,
    ) -> Result<ResultSet> {
        let started = std::time::Instant::now();
        let detail = describe_plan(&plan);
        let estimated = estimated_rows(&plan);
        let rows_returned =
            if analyze { self.execute_inner(plan, txn)?.rows.len() as i64 } else { 0 };
        Ok(ResultSet {
            columns: vec![
                ColumnSchema {
                    name: "node".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "detail".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "estimated_rows".to_string(),
                    column_type: ColumnType::BigInt,
                    nullable: false,
                },
                ColumnSchema {
                    name: "elapsed_ms".to_string(),
                    column_type: ColumnType::BigInt,
                    nullable: false,
                },
                ColumnSchema {
                    name: "rows_returned".to_string(),
                    column_type: ColumnType::BigInt,
                    nullable: false,
                },
            ],
            rows: vec![Row {
                values: vec![
                    Value::Text(if query_plan { "query_plan" } else { "plan" }.to_string()),
                    Value::Text(detail),
                    Value::BigInt(estimated as i64),
                    Value::BigInt(started.elapsed().as_millis() as i64),
                    Value::BigInt(rows_returned),
                ],
            }],
            affected_rows: 0,
        })
    }

    fn analyze(&self, table: Option<&str>, txn: Transaction) -> Result<ResultSet> {
        let mut stats = self.catalog.optimizer_stats()?;
        let tables = match table {
            Some(table) => vec![table.to_string()],
            None => self.catalog.table_names()?,
        };
        let mut affected = 0_u64;
        for table in tables {
            let definition = self.catalog.get_table(&table)?;
            let rows =
                self.rowstore.scan_txn_with_row_ids(&definition, txn, Some(&self.transactions))?;
            stats.tables.insert(table.clone(), TableStats { row_count: rows.len() as u64 });
            for index in self.catalog.indexes_for_table(&table)? {
                let key_count = index.column.split(',').count();
                let mut prefixes = Vec::new();
                for prefix_len in 1..=key_count {
                    let mut distinct = std::collections::BTreeSet::new();
                    let mut null_count = 0_u64;
                    let mut min = None;
                    let mut max = None;
                    for (_, row) in &rows {
                        let values =
                            index_prefix_values(&definition, row, &index.column, prefix_len)?;
                        if values.iter().any(|value| matches!(value, Value::Null)) {
                            null_count += 1;
                        }
                        distinct.insert(
                            values
                                .iter()
                                .map(|value| format!("{value:?}"))
                                .collect::<Vec<_>>()
                                .join("\u{1f}"),
                        );
                        if prefix_len == 1 {
                            let value = values[0].clone();
                            if !matches!(value, Value::Null) {
                                if min.as_ref().is_none_or(|current| {
                                    compare_ordering_local(&value, current)
                                        == Some(std::cmp::Ordering::Less)
                                }) {
                                    min = Some(value.clone());
                                }
                                if max.as_ref().is_none_or(|current| {
                                    compare_ordering_local(&value, current)
                                        == Some(std::cmp::Ordering::Greater)
                                }) {
                                    max = Some(value);
                                }
                            }
                        }
                    }
                    prefixes.push(IndexPrefixStats {
                        prefix_len,
                        distinct_count: distinct.len() as u64,
                        null_count,
                        min,
                        max,
                    });
                }
                stats.indexes.insert(
                    index.name.clone(),
                    IndexStats { row_count: rows.len() as u64, prefixes },
                );
            }
            affected += 1;
        }
        self.catalog.replace_optimizer_stats(stats)?;
        Ok(ResultSet::empty(affected))
    }

    fn show_tables(&self) -> Result<ResultSet> {
        let mut tables = self.catalog.table_names()?;
        tables.sort();
        Ok(ResultSet {
            columns: vec![ColumnSchema {
                name: "table".to_string(),
                column_type: ColumnType::Text,
                nullable: false,
            }],
            rows: tables
                .into_iter()
                .map(|table| Row { values: vec![Value::Text(table)] })
                .collect(),
            affected_rows: 0,
        })
    }

    fn show_schema(&self, table: &str) -> Result<ResultSet> {
        let definition = self.catalog.get_table(table)?;
        Ok(ResultSet {
            columns: vec![
                ColumnSchema {
                    name: "column".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "type".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "nullable".to_string(),
                    column_type: ColumnType::Boolean,
                    nullable: false,
                },
                ColumnSchema {
                    name: "default".to_string(),
                    column_type: ColumnType::Text,
                    nullable: true,
                },
                ColumnSchema {
                    name: "primary_key".to_string(),
                    column_type: ColumnType::Boolean,
                    nullable: false,
                },
            ],
            rows: definition
                .columns
                .iter()
                .enumerate()
                .map(|(index, column)| Row {
                    values: vec![
                        Value::Text(column.name.clone()),
                        Value::Text(format!("{:?}", column.column_type)),
                        Value::Boolean(column.nullable),
                        definition
                            .column_defaults
                            .get(index)
                            .and_then(Clone::clone)
                            .map(|value| Value::Text(format!("{value:?}")))
                            .unwrap_or(Value::Null),
                        Value::Boolean(
                            definition
                                .primary_key
                                .iter()
                                .any(|pk| pk.eq_ignore_ascii_case(&column.name)),
                        ),
                    ],
                })
                .collect(),
            affected_rows: 0,
        })
    }

    fn show_indexes(&self, table: Option<&str>) -> Result<ResultSet> {
        let mut indexes = match table {
            Some(table) => self.catalog.indexes_for_table(table)?,
            None => self.catalog.indexes()?,
        };
        indexes.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(ResultSet {
            columns: vec![
                ColumnSchema {
                    name: "index".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "table".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "column".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
                ColumnSchema {
                    name: "unique".to_string(),
                    column_type: ColumnType::Boolean,
                    nullable: false,
                },
                ColumnSchema {
                    name: "kind".to_string(),
                    column_type: ColumnType::Text,
                    nullable: false,
                },
            ],
            rows: indexes
                .into_iter()
                .map(|index| Row {
                    values: vec![
                        Value::Text(index.name),
                        Value::Text(index.table),
                        Value::Text(index.column),
                        Value::Boolean(index.unique),
                        Value::Text(format!("{:?}", index.kind)),
                    ],
                })
                .collect(),
            affected_rows: 0,
        })
    }

}
