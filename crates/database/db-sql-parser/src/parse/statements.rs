fn parse_statement(statement: AstStatement) -> Result<Statement> {
    match statement {
        AstStatement::CreateTable(create) => parse_create_table(create),
        AstStatement::CreateIndex(create) => parse_create_index(create),
        AstStatement::Drop {
            object_type,
            if_exists,
            names,
            cascade,
            restrict,
            purge,
            temporary,
            table,
        } => parse_drop(ParsedDrop {
            object_type,
            if_exists,
            names,
            cascade,
            restrict,
            purge,
            temporary,
            table,
        }),
        AstStatement::AlterTable(alter) => parse_alter_table(alter),
        AstStatement::Insert(insert) => parse_insert(insert),
        AstStatement::Query(query) => {
            let query = *query;
            match parse_select(query.clone()) {
                Ok(statement) => Ok(statement),
                Err(_) => Ok(Statement::AdvancedQuery(Box::new(query))),
            }
        }
        AstStatement::Update(update) => parse_update(update),
        AstStatement::Delete(delete) => parse_delete(delete),
        AstStatement::StartTransaction { modes, statements, exception, .. } => {
            if !modes.is_empty() || !statements.is_empty() || exception.is_some() {
                return Err(DbError::query("advanced BEGIN forms are not supported"));
            }
            Ok(Statement::Begin)
        }
        AstStatement::Commit { chain, modifier, .. } => {
            if chain || modifier.is_some() {
                return Err(DbError::query("advanced COMMIT forms are not supported"));
            }
            Ok(Statement::Commit)
        }
        AstStatement::Rollback { chain, savepoint } => {
            if chain || savepoint.is_some() {
                return Err(DbError::query("advanced ROLLBACK forms are not supported"));
            }
            Ok(Statement::Rollback)
        }
        AstStatement::Explain {
            analyze,
            verbose,
            query_plan,
            estimate,
            statement,
            format,
            options,
            ..
        } => {
            if verbose || estimate || format.is_some() || options.is_some() {
                return Err(DbError::query("advanced EXPLAIN options are not supported"));
            }
            Ok(Statement::Explain {
                analyze,
                query_plan,
                statement: Box::new(parse_statement(*statement)?),
            })
        }
        _ => Err(DbError::query("unsupported SQL statement for current engine slice")),
    }
}

struct ParsedDrop {
    object_type: ObjectType,
    if_exists: bool,
    names: Vec<sqlparser::ast::ObjectName>,
    cascade: bool,
    restrict: bool,
    purge: bool,
    temporary: bool,
    table: Option<sqlparser::ast::ObjectName>,
}

fn parse_drop(drop: ParsedDrop) -> Result<Statement> {
    if drop.object_type != ObjectType::Table {
        return Err(DbError::query("only DROP TABLE is supported"));
    }
    if drop.names.len() != 1
        || drop.cascade
        || drop.restrict
        || drop.purge
        || drop.temporary
        || drop.table.is_some()
    {
        return Err(DbError::query("advanced DROP TABLE forms are not supported"));
    }
    Ok(Statement::DropTable { name: drop.names[0].to_string(), if_exists: drop.if_exists })
}

fn parse_create_index(create: sqlparser::ast::CreateIndex) -> Result<Statement> {
    if create.concurrently
        || create.if_not_exists
        || create.using.is_some()
        || !create.include.is_empty()
        || create.nulls_distinct.is_some()
        || !create.with.is_empty()
        || create.predicate.is_some()
        || !create.index_options.is_empty()
        || !create.alter_options.is_empty()
    {
        return Err(DbError::query("advanced CREATE INDEX options are not supported"));
    }
    let name = create
        .name
        .ok_or_else(|| DbError::query("CREATE INDEX requires an index name"))?
        .to_string();
    if create.columns.is_empty() {
        return Err(DbError::query("CREATE INDEX requires at least one key"));
    }
    let keys = create.columns.iter().map(parse_index_expr).collect::<Result<Vec<_>>>()?;
    let column = keys.iter().map(IndexExpr::display_name).collect::<Vec<_>>().join(",");
    Ok(Statement::CreateIndex {
        name,
        table: create.table_name.to_string(),
        column,
        keys,
        unique: create.unique,
    })
}

fn parse_index_expr(column: &sqlparser::ast::IndexColumn) -> Result<IndexExpr> {
    if column.operator_class.is_some()
        || column.column.options.asc.is_some()
        || column.column.options.nulls_first.is_some()
        || column.column.with_fill.is_some()
    {
        return Err(DbError::query("CREATE INDEX column options are not supported"));
    }
    match &column.column.expr {
        AstExpr::Identifier(identifier) => Ok(IndexExpr::Column(identifier.value.clone())),
        AstExpr::Function(function) => {
            let name = function
                .name
                .0
                .last()
                .and_then(|part| part.as_ident())
                .map(|ident| ident.value.to_ascii_lowercase())
                .ok_or_else(|| DbError::query("index function name is missing"))?;
            if name != "lower" {
                return Err(DbError::query("only lower(column) expression indexes are supported"));
            }
            let args = function_args(function.args.clone())?;
            let [FunctionArgExpr::Expr(expr)] = &args[..] else {
                return Err(DbError::query(
                    "lower() expression indexes require one column argument",
                ));
            };
            let column = parse_column_reference(expr)
                .ok_or_else(|| DbError::query("lower() expression indexes require a column"))?;
            Ok(IndexExpr::Lower(column.column))
        }
        _ => Err(DbError::query("CREATE INDEX supports only columns and lower(column) keys")),
    }
}

fn parse_alter_table(alter: sqlparser::ast::AlterTable) -> Result<Statement> {
    if alter.if_exists
        || alter.only
        || alter.location.is_some()
        || alter.on_cluster.is_some()
        || alter.table_type.is_some()
        || alter.operations.len() != 1
    {
        return Err(DbError::query("advanced ALTER TABLE forms are not supported"));
    }
    let operation = alter.operations.into_iter().next().expect("checked one operation");
    match operation {
        AlterTableOperation::AddColumn { if_not_exists, column_def, column_position, .. } => {
            if if_not_exists || column_position.is_some() {
                return Err(DbError::query(
                    "advanced ALTER TABLE ADD COLUMN forms are not supported",
                ));
            }
            let ParsedColumn { schema: column, default_value, primary_key } =
                parse_column(column_def)?;
            if primary_key {
                return Err(DbError::query("ALTER TABLE ADD COLUMN PRIMARY KEY is not supported"));
            }
            Ok(Statement::AlterTableAddColumn {
                table: alter.name.to_string(),
                column,
                default_value,
            })
        }
        AlterTableOperation::DropColumn { column_names, if_exists, drop_behavior, .. } => {
            if column_names.len() != 1 || drop_behavior.is_some() {
                return Err(DbError::query(
                    "ALTER TABLE DROP COLUMN supports exactly one column without CASCADE/RESTRICT",
                ));
            }
            Ok(Statement::AlterTableDropColumn {
                table: alter.name.to_string(),
                column: column_names[0].value.clone(),
                if_exists,
            })
        }
        AlterTableOperation::RenameColumn { old_column_name, new_column_name } => {
            Ok(Statement::AlterTableRenameColumn {
                table: alter.name.to_string(),
                old_column: old_column_name.value,
                new_column: new_column_name.value,
            })
        }
        _ => Err(DbError::query("ALTER TABLE supports ADD COLUMN, DROP COLUMN, and RENAME COLUMN")),
    }
}

fn parse_create_table(create: sqlparser::ast::CreateTable) -> Result<Statement> {
    if create.query.is_some() {
        return Err(DbError::query("CREATE TABLE AS is not supported"));
    }
    if create.columns.is_empty() {
        return Err(DbError::query("CREATE TABLE requires at least one column"));
    }

    let parsed = create.columns.into_iter().map(parse_column).collect::<Result<Vec<_>>>()?;
    let mut columns = Vec::with_capacity(parsed.len());
    let mut column_defaults = Vec::with_capacity(parsed.len());
    let mut primary_key = Vec::new();
    for ParsedColumn { schema, default_value, primary_key: is_primary_key } in parsed {
        if is_primary_key {
            primary_key.push(schema.name.clone());
        }
        columns.push(schema);
        column_defaults.push(default_value);
    }
    Ok(Statement::CreateTable {
        name: create.name.to_string(),
        columns,
        column_defaults,
        primary_key,
    })
}

fn parse_insert(insert: sqlparser::ast::Insert) -> Result<Statement> {
    if !insert.assignments.is_empty() {
        return Err(DbError::query("INSERT ... SET is not supported"));
    }
    if insert.returning.is_some()
        || insert.on.is_some()
        || insert.table_alias.is_some()
        || insert.or.is_some()
        || insert.ignore
        || insert.replace_into
    {
        return Ok(Statement::AdvancedInsert(Box::new(insert)));
    }

    let source = insert.source.ok_or_else(|| DbError::query("INSERT requires VALUES clause"))?;
    let rows = match *source.body {
        SetExpr::Values(values) => {
            if values.rows.is_empty() {
                return Err(DbError::query("INSERT requires at least one VALUES row"));
            }
            values.rows
        }
        _ => return Err(DbError::query("INSERT requires a VALUES clause")),
    };

    let rows = rows
        .into_iter()
        .map(|row| row.into_iter().map(parse_expr_as_value).collect::<Result<Vec<_>>>())
        .collect::<Result<Vec<_>>>()?;
    let columns = if insert.columns.is_empty() {
        None
    } else {
        Some(insert.columns.into_iter().map(|column| column.value).collect())
    };
    if rows.len() == 1 {
        Ok(Statement::Insert {
            table: insert.table.to_string(),
            columns,
            values: rows.into_iter().next().unwrap_or_default(),
        })
    } else {
        Ok(Statement::InsertRows { table: insert.table.to_string(), columns, rows })
    }
}
