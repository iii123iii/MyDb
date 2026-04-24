use db_catalog::Catalog;
use db_rowstore::RowStore;
use db_sql_parser::parse_sql;
use db_sql_parser::{
    ColumnRef, ComparisonOp, FilterExpr, Projection, SelectSource, Statement, TableRef,
};
use db_types::{ColumnSchema, ColumnType, Value};

use crate::SqlExecutor;

fn users_columns() -> Vec<ColumnSchema> {
    vec![
        ColumnSchema { name: "id".to_string(), column_type: ColumnType::Integer, nullable: false },
        ColumnSchema { name: "name".to_string(), column_type: ColumnType::Text, nullable: false },
    ]
}

fn posts_columns() -> Vec<ColumnSchema> {
    vec![
        ColumnSchema { name: "id".to_string(), column_type: ColumnType::Integer, nullable: false },
        ColumnSchema {
            name: "user_id".to_string(),
            column_type: ColumnType::Integer,
            nullable: false,
        },
        ColumnSchema { name: "title".to_string(), column_type: ColumnType::Text, nullable: false },
    ]
}

#[test]
fn select_and_delete_support_where_filters() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create table");
    executor
        .execute(Statement::Insert {
            table: "users".to_string(),
            columns: None,
            values: vec![Value::Integer(1), Value::Text("alice".to_string())],
        })
        .expect("insert alice");
    executor
        .execute(Statement::Insert {
            table: "users".to_string(),
            columns: None,
            values: vec![Value::Integer(2), Value::Text("bob".to_string())],
        })
        .expect("insert bob");

    let selected = executor
        .execute(Statement::Select {
            source: Box::new(SelectSource::Table(TableRef {
                name: "users".to_string(),
                alias: None,
            })),
            projection: Projection::Wildcard,
            filter: Some(FilterExpr::Comparison {
                column: ColumnRef { table: None, column: "id".to_string() },
                op: ComparisonOp::Eq,
                value: Value::Integer(2),
            }),
            order_by: Vec::new(),
            limit: None,
            offset: None,
        })
        .expect("select filtered");
    assert_eq!(selected.rows.len(), 1);

    let deleted = executor
        .execute(Statement::Delete {
            table: "users".to_string(),
            filter: Some(FilterExpr::Comparison {
                column: ColumnRef { table: None, column: "name".to_string() },
                op: ComparisonOp::Eq,
                value: Value::Text("alice".to_string()),
            }),
        })
        .expect("delete filtered");
    assert_eq!(deleted.affected_rows, 1);
}

#[test]
fn update_projection_and_limit_work() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create table");
    executor
        .execute(Statement::Insert {
            table: "users".to_string(),
            columns: Some(vec!["name".to_string(), "id".to_string()]),
            values: vec![Value::Text("alice".to_string()), Value::Integer(1)],
        })
        .expect("insert with column list");

    let updated = executor
        .execute(Statement::Update {
            table: "users".to_string(),
            assignments: vec![("name".to_string(), Value::Text("bob".to_string()))],
            filter: Some(FilterExpr::Comparison {
                column: ColumnRef { table: None, column: "id".to_string() },
                op: ComparisonOp::Eq,
                value: Value::Integer(1),
            }),
        })
        .expect("update row");
    assert_eq!(updated.affected_rows, 1);

    let selected = executor
        .execute(parse_sql("SELECT name FROM users LIMIT 1;").expect("parse select"))
        .expect("select projection");
    assert_eq!(selected.columns.len(), 1);
    assert_eq!(selected.rows[0].values, vec![Value::Text("bob".to_string())]);
}

#[test]
fn rejects_schema_violations_and_unknown_filter_columns() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create table");

    let error = executor
        .execute(Statement::Insert {
            table: "users".to_string(),
            columns: None,
            values: vec![Value::Integer(1), Value::Null],
        })
        .expect_err("not-null insert should fail");
    assert!(error.to_string().contains("cannot be null"));

    executor
        .execute(Statement::Insert {
            table: "users".to_string(),
            columns: None,
            values: vec![Value::Integer(1), Value::Text("alice".to_string())],
        })
        .expect("insert row");

    let error = executor
        .execute(Statement::Update {
            table: "users".to_string(),
            assignments: vec![("name".to_string(), Value::Null)],
            filter: None,
        })
        .expect_err("not-null update should fail");
    assert!(error.to_string().contains("cannot be null"));

    let error = executor
        .execute(parse_sql("SELECT * FROM users WHERE missing = 1;").expect("parse"))
        .expect_err("unknown filter should fail");
    assert!(error.to_string().contains("unknown filter column"));

    let error = executor
        .execute(parse_sql("DELETE FROM users WHERE missing = 1;").expect("parse"))
        .expect_err("unknown delete filter should fail");
    assert!(error.to_string().contains("unknown filter column"));
}

#[test]
fn order_by_offset_aggregates_and_join_work() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create users");
    executor
        .execute(Statement::CreateTable { name: "posts".to_string(), columns: posts_columns() })
        .expect("create posts");

    for (id, name) in [(2, "bob"), (1, "alice"), (3, "carol")] {
        executor
            .execute(Statement::Insert {
                table: "users".to_string(),
                columns: None,
                values: vec![Value::Integer(id), Value::Text(name.to_string())],
            })
            .expect("insert user");
    }
    for (id, user_id, title) in [(10, 1, "hello"), (11, 1, "world"), (12, 2, "rust")] {
        executor
            .execute(Statement::Insert {
                table: "posts".to_string(),
                columns: None,
                values: vec![
                    Value::Integer(id),
                    Value::Integer(user_id),
                    Value::Text(title.to_string()),
                ],
            })
            .expect("insert post");
    }

    let ordered = executor
        .execute(
            parse_sql("SELECT id FROM users ORDER BY name OFFSET 1 LIMIT 1;")
                .expect("parse ordered"),
        )
        .expect("execute ordered");
    assert_eq!(ordered.rows[0].values, vec![Value::Integer(2)]);

    let aggregate = executor
        .execute(
            parse_sql("SELECT COUNT(*), SUM(id), AVG(id), MIN(name), MAX(name) FROM users;")
                .expect("parse aggregate"),
        )
        .expect("execute aggregate");
    assert_eq!(aggregate.rows[0].values[0], Value::BigInt(3));
    assert_eq!(aggregate.rows[0].values[1], Value::BigInt(6));
    assert_eq!(aggregate.rows[0].values[2], Value::BigInt(2));
    assert_eq!(aggregate.rows[0].values[3], Value::Text("alice".to_string()));
    assert_eq!(aggregate.rows[0].values[4], Value::Text("carol".to_string()));

    let joined = executor.execute(parse_sql(
        "SELECT u.name, p.title FROM users AS u INNER JOIN posts AS p ON u.id = p.user_id ORDER BY p.title;",
    ).expect("parse join")).expect("execute join");
    assert_eq!(joined.rows.len(), 3);
    assert_eq!(
        joined.rows[0].values,
        vec![Value::Text("alice".to_string()), Value::Text("hello".to_string())]
    );
    assert_eq!(
        joined.rows[2].values,
        vec![Value::Text("alice".to_string()), Value::Text("world".to_string())]
    );
}

#[test]
fn indexed_join_preserves_select_star_column_order() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create users");
    executor
        .execute(Statement::CreateTable { name: "posts".to_string(), columns: posts_columns() })
        .expect("create posts");
    executor
        .execute(parse_sql("INSERT INTO users VALUES (1, 'alice');").expect("parse"))
        .expect("insert user");
    executor
        .execute(parse_sql("INSERT INTO posts VALUES (10, 1, 'hello');").expect("parse"))
        .expect("insert post");
    executor
        .execute(parse_sql("CREATE INDEX idx_users_id ON users (id);").expect("parse"))
        .expect("create left index");

    let joined = executor
        .execute(
            parse_sql("SELECT * FROM users AS u INNER JOIN posts AS p ON u.id = p.user_id;")
                .expect("parse join"),
        )
        .expect("execute indexed join");

    assert_eq!(
        joined.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(),
        vec!["u.id", "u.name", "p.id", "p.user_id", "p.title"]
    );
    assert_eq!(
        joined.rows[0].values,
        vec![
            Value::Integer(1),
            Value::Text("alice".to_string()),
            Value::Integer(10),
            Value::Integer(1),
            Value::Text("hello".to_string()),
        ]
    );
}

#[test]
fn ambiguous_join_column_is_rejected() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(Statement::CreateTable { name: "users".to_string(), columns: users_columns() })
        .expect("create users");
    executor
        .execute(Statement::CreateTable { name: "posts".to_string(), columns: posts_columns() })
        .expect("create posts");

    let error = executor
        .execute(
            parse_sql("SELECT id FROM users INNER JOIN posts ON users.id = posts.user_id;")
                .expect("parse"),
        )
        .expect_err("ambiguous projection should fail");
    assert!(error.to_string().contains("ambiguous"));
}

#[test]
fn create_index_supports_equality_range_and_mutations() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(
            parse_sql("CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);").expect("parse"),
        )
        .expect("create");
    executor
        .execute(parse_sql("INSERT INTO users VALUES (1, 17), (2, 21), (3, 30);").expect("parse"))
        .expect("insert");
    executor
        .execute(parse_sql("CREATE INDEX idx_users_age ON users (age);").expect("parse"))
        .expect("create index");

    let selected = executor
        .execute(
            parse_sql("SELECT id FROM users WHERE age >= 18 AND age < 30 ORDER BY id;")
                .expect("parse"),
        )
        .expect("select");
    assert_eq!(selected.rows.len(), 1);
    assert_eq!(selected.rows[0].values, vec![Value::Integer(2)]);

    executor
        .execute(parse_sql("UPDATE users SET age = 19 WHERE id = 1;").expect("parse"))
        .expect("update");
    let selected = executor
        .execute(parse_sql("SELECT id FROM users WHERE age = 19;").expect("parse"))
        .expect("select updated");
    assert_eq!(selected.rows[0].values, vec![Value::Integer(1)]);

    executor
        .execute(parse_sql("DELETE FROM users WHERE age = 19;").expect("parse"))
        .expect("delete");
    let selected = executor
        .execute(parse_sql("SELECT id FROM users WHERE age = 19;").expect("parse"))
        .expect("select deleted");
    assert!(selected.rows.is_empty());
}
