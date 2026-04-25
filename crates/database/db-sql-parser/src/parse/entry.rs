pub fn parse_sql(sql: &str) -> Result<Statement> {
    let mut script = parse_sql_script(sql)?;
    if script.statements.len() != 1 {
        return Err(DbError::query("only a single SQL statement is supported per request"));
    }
    Ok(script.statements.remove(0).statement)
}

pub fn parse_sql_script(sql: &str) -> Result<SqlScript> {
    if let Some(statement) = parse_introspection_statement(sql)? {
        return Ok(SqlScript {
            statements: vec![SqlStatementNode {
                original_sql: sql.trim().trim_end_matches(';').to_string(),
                statement,
            }],
        });
    }
    let generic = GenericDialect {};
    let statements = match Parser::parse_sql(&generic, sql) {
        Ok(statements) => statements,
        Err(generic_error) => {
            let postgres = PostgreSqlDialect {};
            match Parser::parse_sql(&postgres, sql) {
                Ok(statements) => statements,
                Err(postgres_error) => {
                    parse_update_delete_returning(sql).map_err(|returning_error| {
                        DbError::query(format!(
                            "SQL parse error: {generic_error}; PostgreSQL fallback error: {postgres_error}; RETURNING fallback error: {returning_error}"
                        ))
                    })?
                }
            }
        }
    };
    if statements.is_empty() {
        return Err(DbError::query("expected a SQL statement"));
    }
    let statements = statements
        .into_iter()
        .map(|statement| {
            let original_sql = statement.to_string();
            parse_statement(statement).map(|statement| SqlStatementNode { original_sql, statement })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SqlScript { statements })
}

fn parse_update_delete_returning(sql: &str) -> std::result::Result<Vec<AstStatement>, String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let lowered = trimmed.to_ascii_lowercase();
    if !(lowered.starts_with("update ") || lowered.starts_with("delete ")) {
        return Err("statement is not UPDATE/DELETE".to_string());
    }
    let Some(returning_at) = lowered.rfind(" returning ") else {
        return Err("statement does not contain RETURNING".to_string());
    };
    let base_sql = trimmed[..returning_at].trim();
    let returning_sql = trimmed[returning_at + " returning ".len()..].trim();
    if returning_sql.is_empty() {
        return Err("RETURNING list is empty".to_string());
    }

    let generic = GenericDialect {};
    let mut statements =
        Parser::parse_sql(&generic, base_sql).map_err(|error| error.to_string())?;
    if statements.len() != 1 {
        return Err("RETURNING fallback supports one statement".to_string());
    }
    let returning = parse_returning_projection(returning_sql)?;
    match &mut statements[0] {
        AstStatement::Update(update) => update.returning = Some(returning),
        AstStatement::Delete(delete) => delete.returning = Some(returning),
        _ => return Err("base statement is not UPDATE/DELETE".to_string()),
    }
    Ok(statements)
}

fn parse_returning_projection(returning_sql: &str) -> std::result::Result<Vec<SelectItem>, String> {
    let generic = GenericDialect {};
    let shim = format!("SELECT {returning_sql} FROM __returning__");
    let mut statements = Parser::parse_sql(&generic, &shim).map_err(|error| error.to_string())?;
    let Some(AstStatement::Query(query)) = statements.pop() else {
        return Err("RETURNING projection did not parse as SELECT".to_string());
    };
    let SetExpr::Select(select) = *query.body else {
        return Err("RETURNING projection did not parse as simple SELECT".to_string());
    };
    Ok(select.projection)
}

fn parse_introspection_statement(sql: &str) -> Result<Option<Statement>> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let upper_trimmed = trimmed.to_ascii_uppercase();
    if upper_trimmed == "BACKUP START" {
        return Ok(Some(Statement::BackupStart { path: None }));
    }
    if upper_trimmed.starts_with("BACKUP START ") {
        let path = trimmed["BACKUP START ".len()..].trim();
        if path.is_empty() {
            return Ok(Some(Statement::BackupStart { path: None }));
        }
        return Ok(Some(Statement::BackupStart { path: Some(unquote_sql_literal(path)) }));
    }
    let parts = trimmed.split_whitespace().collect::<Vec<_>>();
    let upper = parts.iter().map(|part| part.to_ascii_uppercase()).collect::<Vec<_>>();
    Ok(match upper.as_slice() {
        [show, tables] if show == "SHOW" && tables == "TABLES" => Some(Statement::ShowTables),
        [show, schema, table] if show == "SHOW" && schema == "SCHEMA" => {
            Some(Statement::ShowSchema { table: parts[2].to_string() })
        }
        [show, indexes] if show == "SHOW" && indexes == "INDEXES" => {
            Some(Statement::ShowIndexes { table: None })
        }
        [show, indexes, table] if show == "SHOW" && indexes == "INDEXES" => {
            Some(Statement::ShowIndexes { table: Some(parts[2].to_string()) })
        }
        [checkpoint] if checkpoint == "CHECKPOINT" => Some(Statement::Checkpoint),
        [vacuum] if vacuum == "VACUUM" => Some(Statement::Vacuum),
        [backup, status] if backup == "BACKUP" && status == "STATUS" => {
            Some(Statement::BackupStatus)
        }
        [backup, finish] if backup == "BACKUP" && finish == "FINISH" => {
            Some(Statement::BackupFinish)
        }
        [show, storage, status] if show == "SHOW" && storage == "STORAGE" && status == "STATUS" => {
            Some(Statement::ShowStorageStatus)
        }
        [show, replication, status]
            if show == "SHOW" && replication == "REPLICATION" && status == "STATUS" =>
        {
            Some(Statement::ShowReplicationStatus)
        }
        [show, compatibility] if show == "SHOW" && compatibility == "COMPATIBILITY" => {
            Some(Statement::ShowCompatibility)
        }
        [analyze] if analyze == "ANALYZE" => Some(Statement::Analyze { table: None }),
        [analyze, table] if analyze == "ANALYZE" => {
            Some(Statement::Analyze { table: Some(parts[1].to_string()) })
        }
        _ => None,
    })
}

fn unquote_sql_literal(value: &str) -> String {
    value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
        .or_else(|| value.strip_prefix('"').and_then(|value| value.strip_suffix('"')))
        .unwrap_or(value)
        .to_string()
}

pub fn parse_execution_batch(sql: &str) -> Result<ExecutionBatch> {
    Ok(ExecutionBatch {
        statements: parse_sql_script(sql)?
            .statements
            .into_iter()
            .map(|statement| statement.statement)
            .collect(),
    })
}
