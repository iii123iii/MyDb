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

fn create_table(name: &str, columns: Vec<ColumnSchema>) -> Statement {
    Statement::CreateTable {
        name: name.to_string(),
        column_defaults: vec![None; columns.len()],
        primary_key: Vec::new(),
        columns,
    }
}

fn exec_sql(executor: &SqlExecutor, sql: &str) -> db_common::Result<db_types::ResultSet> {
    executor.execute(parse_sql(sql).expect("parse sql"))
}

#[test]
fn select_and_delete_support_where_filters() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor.execute(create_table("users", users_columns())).expect("create table");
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
            group_by: Vec::new(),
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
    executor.execute(create_table("users", users_columns())).expect("create table");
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
    executor.execute(create_table("users", users_columns())).expect("create table");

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
    executor.execute(create_table("users", users_columns())).expect("create users");
    executor.execute(create_table("posts", posts_columns())).expect("create posts");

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
fn group_by_supports_grouped_projection_and_aggregates() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(
            parse_sql("CREATE TABLE sales (category TEXT NOT NULL, amount INT NOT NULL);")
                .expect("parse create"),
        )
        .expect("create");
    executor
        .execute(
            parse_sql(
                "INSERT INTO sales VALUES ('books', 10), ('games', 7), ('books', 5), ('games', 3);",
            )
            .expect("parse insert"),
        )
        .expect("insert");

    let grouped = executor
        .execute(
            parse_sql(
                "SELECT category, COUNT(*) AS count, SUM(amount) AS total FROM sales GROUP BY category ORDER BY category;",
            )
            .expect("parse group by"),
        )
        .expect("execute group by");
    assert_eq!(
        grouped.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(),
        vec!["category", "count", "total"]
    );
    assert_eq!(
        grouped.rows[0].values,
        vec![Value::Text("books".to_string()), Value::BigInt(2), Value::BigInt(15)]
    );
    assert_eq!(
        grouped.rows[1].values,
        vec![Value::Text("games".to_string()), Value::BigInt(2), Value::BigInt(10)]
    );

    let distinct_groups = executor
        .execute(
            parse_sql("SELECT category FROM sales GROUP BY category ORDER BY category;")
                .expect("parse"),
        )
        .expect("execute group projection");
    assert_eq!(distinct_groups.rows.len(), 2);

    executor
        .execute(parse_sql("CREATE TABLE ids (id INT NOT NULL);").expect("parse"))
        .expect("create ids");
    executor
        .execute(parse_sql("INSERT INTO ids VALUES (2), (1), (2);").expect("parse"))
        .expect("insert ids");
    let wildcard_groups = executor
        .execute(parse_sql("SELECT * FROM ids GROUP BY id ORDER BY id;").expect("parse"))
        .expect("execute wildcard group projection");
    assert_eq!(
        wildcard_groups.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(2)]
    );

    let error = executor
        .execute(parse_sql("SELECT category, amount FROM sales GROUP BY category;").expect("parse"))
        .expect_err("ungrouped projection should fail");
    assert!(error.to_string().contains("must appear in GROUP BY"));

    let error = executor
        .execute(parse_sql("SELECT * FROM sales GROUP BY category;").expect("parse"))
        .expect_err("wildcard should fail when not all columns are grouped");
    assert!(error.to_string().contains("wildcard projection"));
}

#[test]
fn drop_table_removes_table_rows_and_indexes() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(
            parse_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);").expect("parse"),
        )
        .expect("create");
    executor
        .execute(parse_sql("INSERT INTO users VALUES (1, 'alice');").expect("parse"))
        .expect("insert");
    executor
        .execute(parse_sql("CREATE INDEX idx_users_name ON users (name);").expect("parse"))
        .expect("create index");

    executor.execute(parse_sql("DROP TABLE users;").expect("parse")).expect("drop");

    let select_error = executor
        .execute(parse_sql("SELECT * FROM users;").expect("parse"))
        .expect_err("dropped table should be unknown");
    assert!(select_error.to_string().contains("unknown table"));

    let indexes =
        executor.execute(parse_sql("SHOW INDEXES;").expect("parse")).expect("show indexes");
    assert!(
        !indexes.rows.iter().any(|row| row.values[0] == Value::Text("idx_users_name".to_string()))
    );

    executor
        .execute(parse_sql("DROP TABLE IF EXISTS users;").expect("parse"))
        .expect("drop missing if exists");
}

#[test]
fn indexed_join_preserves_select_star_column_order() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor.execute(create_table("users", users_columns())).expect("create users");
    executor.execute(create_table("posts", posts_columns())).expect("create posts");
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
    executor.execute(create_table("users", users_columns())).expect("create users");
    executor.execute(create_table("posts", posts_columns())).expect("create posts");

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

#[test]
fn unique_primary_alter_explain_and_show_work() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    executor
        .execute(parse_sql("CREATE TABLE users (id INT PRIMARY KEY, name TEXT);").expect("parse"))
        .expect("create");
    executor
        .execute(parse_sql("INSERT INTO users VALUES (1, 'alice');").expect("parse"))
        .expect("insert");
    let duplicate = executor
        .execute(parse_sql("INSERT INTO users VALUES (1, 'again');").expect("parse"))
        .expect_err("primary key duplicate");
    assert!(duplicate.to_string().contains("unique"));

    executor
        .execute(parse_sql("ALTER TABLE users ADD COLUMN age INT DEFAULT 42;").expect("parse"))
        .expect("alter");
    let selected =
        executor.execute(parse_sql("SELECT age FROM users;").expect("parse")).expect("select age");
    assert_eq!(selected.rows[0].values, vec![Value::Integer(42)]);

    executor
        .execute(parse_sql("CREATE UNIQUE INDEX idx_users_name ON users (name);").expect("parse"))
        .expect("unique index");
    let indexes =
        executor.execute(parse_sql("SHOW INDEXES users;").expect("parse")).expect("show indexes");
    assert!(
        indexes.rows.iter().any(|row| row.values[0] == Value::Text("idx_users_name".to_string()))
    );

    let explain = executor
        .execute(parse_sql("EXPLAIN QUERY PLAN SELECT * FROM users WHERE id = 1;").expect("parse"))
        .expect("explain");
    assert!(matches!(explain.rows[0].values[1], Value::Text(_)));
}

#[test]
fn batch_update_rejects_duplicate_unique_values() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(
        &executor,
        "CREATE TABLE users (id INT NOT NULL, email TEXT NOT NULL, active INT NOT NULL);",
    )
    .expect("create users");
    exec_sql(&executor, "CREATE UNIQUE INDEX idx_users_email ON users (email);")
        .expect("create unique index");
    exec_sql(
        &executor,
        "INSERT INTO users VALUES (1, 'a@example.com', 1), (2, 'b@example.com', 1);",
    )
    .expect("insert users");

    let duplicate =
        exec_sql(&executor, "UPDATE users SET email = 'same@example.com' WHERE active = 1;")
            .expect_err("batch duplicate should fail");
    assert!(duplicate.to_string().contains("unique"));

    exec_sql(&executor, "UPDATE users SET email = email WHERE active = 1;")
        .expect("distinct batch update");
    let selected = exec_sql(&executor, "SELECT email FROM users ORDER BY id;").expect("select");
    assert_eq!(
        selected.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Text("a@example.com".to_string()), Value::Text("b@example.com".to_string())]
    );
}

#[test]
fn advanced_queries_support_subqueries_ctes_sets_and_having() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(&executor, "CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create users");
    exec_sql(&executor, "CREATE TABLE posts (id INT NOT NULL, user_id INT NOT NULL);")
        .expect("create posts");
    exec_sql(&executor, "INSERT INTO users VALUES (1, 'alice'), (2, 'bob'), (3, 'carol');")
        .expect("insert users");
    exec_sql(&executor, "INSERT INTO posts VALUES (10, 1), (11, 1), (12, 2);")
        .expect("insert posts");

    let in_subquery = exec_sql(
        &executor,
        "SELECT id FROM users WHERE id IN (SELECT user_id FROM posts) ORDER BY id;",
    )
    .expect("execute in subquery");
    assert_eq!(
        in_subquery.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(2)]
    );

    let scalar = exec_sql(
        &executor,
        "SELECT name, (SELECT MAX(user_id) FROM posts) AS max_user FROM users WHERE id = 1;",
    )
    .expect("execute scalar subquery");
    assert_eq!(scalar.rows[0].values, vec![Value::Text("alice".to_string()), Value::Integer(2)]);

    let cte = exec_sql(
        &executor,
        "WITH active AS (SELECT user_id FROM posts), names AS (SELECT user_id FROM active) SELECT user_id FROM names ORDER BY user_id LIMIT 2;",
    )
    .expect("execute cte");
    assert_eq!(
        cte.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(1)]
    );

    let union = exec_sql(
        &executor,
        "SELECT user_id FROM posts WHERE user_id = 1 UNION SELECT user_id FROM posts WHERE user_id = 2 ORDER BY user_id;",
    )
    .expect("execute union");
    assert_eq!(
        union.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(2)]
    );

    let except = exec_sql(
        &executor,
        "SELECT user_id FROM posts EXCEPT SELECT id FROM users WHERE id = 2 ORDER BY user_id;",
    )
    .expect("execute except");
    assert_eq!(except.rows.len(), 1);
    assert_eq!(except.rows[0].values, vec![Value::Integer(1)]);

    let having = exec_sql(
        &executor,
        "SELECT user_id, COUNT(*) AS count FROM posts GROUP BY user_id HAVING COUNT(*) > 1;",
    )
    .expect("execute having");
    assert_eq!(having.rows.len(), 1);
    assert_eq!(having.rows[0].values, vec![Value::Integer(1), Value::BigInt(2)]);

    let distinct = exec_sql(&executor, "SELECT DISTINCT user_id FROM posts ORDER BY user_id;")
        .expect("execute distinct");
    assert_eq!(
        distinct.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(2)]
    );

    let distinct_cte = exec_sql(
        &executor,
        "WITH active AS (SELECT DISTINCT user_id FROM posts) SELECT user_id FROM active ORDER BY user_id;",
    )
    .expect("execute cte distinct");
    assert_eq!(
        distinct_cte.rows.iter().map(|row| row.values[0].clone()).collect::<Vec<_>>(),
        vec![Value::Integer(1), Value::Integer(2)]
    );
}

#[test]
fn null_predicates_filter_rows() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(&executor, "CREATE TABLE users (id INT NOT NULL, age INT);").expect("create users");
    exec_sql(&executor, "INSERT INTO users VALUES (1, NULL), (2, 42);").expect("insert users");

    let nulls = exec_sql(&executor, "SELECT id FROM users WHERE age IS NULL;").expect("is null");
    assert_eq!(nulls.rows[0].values, vec![Value::Integer(1)]);

    let non_nulls =
        exec_sql(&executor, "SELECT id FROM users WHERE age IS NOT NULL;").expect("is not null");
    assert_eq!(non_nulls.rows[0].values, vec![Value::Integer(2)]);
}

#[test]
fn advanced_select_supports_outer_cross_non_equality_and_correlated_joins() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(&executor, "CREATE TABLE users (id INT NOT NULL, age INT NOT NULL);")
        .expect("create users");
    exec_sql(
        &executor,
        "CREATE TABLE posts (id INT NOT NULL, user_id INT NOT NULL, score INT NOT NULL);",
    )
    .expect("create posts");
    exec_sql(&executor, "CREATE TABLE tags (post_id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create tags");
    exec_sql(&executor, "INSERT INTO users VALUES (1, 10), (2, 20), (3, 30);")
        .expect("insert users");
    exec_sql(&executor, "INSERT INTO posts VALUES (10, 1, 15), (11, 1, 25), (12, 4, 40);")
        .expect("insert posts");
    exec_sql(&executor, "INSERT INTO tags VALUES (10, 'rust'), (12, 'sql');").expect("insert tags");

    let left = exec_sql(
        &executor,
        "SELECT u.id AS user_id, p.id AS post_id FROM users u LEFT JOIN posts p ON u.id = p.user_id ORDER BY user_id, post_id;",
    )
    .expect("left join");
    assert_eq!(left.rows.len(), 4);
    assert_eq!(left.rows[3].values, vec![Value::Integer(3), Value::Null]);

    let right = exec_sql(
        &executor,
        "SELECT u.id AS user_id, p.id AS post_id FROM users u RIGHT JOIN posts p ON u.id = p.user_id ORDER BY post_id;",
    )
    .expect("right join");
    assert_eq!(right.rows[2].values, vec![Value::Null, Value::Integer(12)]);

    let full = exec_sql(
        &executor,
        "SELECT u.id AS user_id, p.id AS post_id FROM users u FULL OUTER JOIN posts p ON u.id = p.user_id ORDER BY user_id, post_id;",
    )
    .expect("full join");
    assert!(full.rows.iter().any(|row| row.values == vec![Value::Integer(3), Value::Null]));
    assert!(full.rows.iter().any(|row| row.values == vec![Value::Null, Value::Integer(12)]));

    let cross = exec_sql(&executor, "SELECT u.id, t.name FROM users u CROSS JOIN tags t;")
        .expect("cross join");
    assert_eq!(cross.rows.len(), 6);

    let non_equality = exec_sql(
        &executor,
        "SELECT u.id AS user_id, p.id AS post_id FROM users u JOIN posts p ON u.age < p.score ORDER BY user_id, post_id;",
    )
    .expect("non-equality join");
    assert_eq!(non_equality.rows.len(), 6);

    let correlated = exec_sql(
        &executor,
        "SELECT u.id AS user_id, p.id AS post_id, t.name AS tag_name FROM users u JOIN posts p ON u.id = p.user_id LEFT JOIN tags t ON t.post_id = p.id AND u.age < p.score ORDER BY post_id, tag_name;",
    )
    .expect("correlated left-deep join");
    assert_eq!(
        correlated.rows,
        vec![
            db_types::Row {
                values: vec![
                    Value::Integer(1),
                    Value::Integer(10),
                    Value::Text("rust".to_string())
                ]
            },
            db_types::Row { values: vec![Value::Integer(1), Value::Integer(11), Value::Null] },
        ]
    );
}

#[test]
fn advanced_mutations_support_expressions_returning_delete_limits_and_alter() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(
        &executor,
        "CREATE TABLE items (id INT PRIMARY KEY, name TEXT NOT NULL, qty INT NOT NULL, note TEXT);",
    )
    .expect("create items");

    let inserted = exec_sql(
        &executor,
        "INSERT INTO items (id, name, qty, note) VALUES (1, 'Widget', 5, 'drop'), (2, 'Gadget', 2, 'keep') RETURNING id, lower(name) AS slug, qty + 1 AS next_qty;",
    )
    .expect("insert returning");
    assert_eq!(
        inserted.rows[0].values,
        vec![Value::Integer(1), Value::Text("widget".to_string()), Value::Integer(6)]
    );

    let updated =
        exec_sql(&executor, "UPDATE items SET qty = qty + 3 WHERE id = 1 RETURNING id, qty;")
            .expect("update returning");
    assert_eq!(updated.rows[0].values, vec![Value::Integer(1), Value::Integer(8)]);

    let updated = exec_sql(&executor, "UPDATE items SET qty = qty + 1 WHERE id = 1;")
        .expect("computed update without returning");
    assert_eq!(updated.affected_rows, 1);

    let deleted = exec_sql(&executor, "DELETE FROM items ORDER BY qty ASC LIMIT 1 RETURNING id;")
        .expect("delete returning");
    assert_eq!(deleted.rows[0].values, vec![Value::Integer(2)]);

    exec_sql(&executor, "ALTER TABLE items RENAME COLUMN name TO title;").expect("rename column");
    exec_sql(&executor, "ALTER TABLE items DROP COLUMN note;").expect("drop column");
    let selected =
        exec_sql(&executor, "SELECT id, title, qty FROM items;").expect("select after alter");
    assert_eq!(
        selected.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(),
        vec!["id", "title", "qty"]
    );
    assert_eq!(
        selected.rows[0].values,
        vec![Value::Integer(1), Value::Text("Widget".to_string()), Value::Integer(9)]
    );
}

#[test]
fn composite_expression_indexes_and_upserts_work() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(
        &executor,
        "CREATE TABLE accounts (tenant INT NOT NULL, email TEXT NOT NULL, visits INT NOT NULL);",
    )
    .expect("create accounts");
    exec_sql(
        &executor,
        "CREATE UNIQUE INDEX idx_accounts_tenant_email ON accounts (tenant, lower(email));",
    )
    .expect("create composite expression index");
    exec_sql(&executor, "INSERT INTO accounts VALUES (1, 'Alice@Example.com', 1);")
        .expect("insert account");

    let duplicate = exec_sql(&executor, "INSERT INTO accounts VALUES (1, 'alice@example.com', 2);")
        .expect_err("case-insensitive composite duplicate");
    assert!(duplicate.to_string().contains("unique"));

    let upserted = exec_sql(
        &executor,
        "INSERT INTO accounts VALUES (1, 'ALICE@example.com', 5) ON CONFLICT DO UPDATE SET visits = excluded.visits RETURNING tenant, lower(email), visits;",
    )
    .expect("upsert");
    assert_eq!(
        upserted.rows[0].values,
        vec![Value::Integer(1), Value::Text("alice@example.com".to_string()), Value::Integer(5)]
    );

    let ignored = exec_sql(
        &executor,
        "INSERT INTO accounts VALUES (1, 'alice@example.com', 9) ON CONFLICT DO NOTHING RETURNING visits;",
    )
    .expect("upsert do nothing");
    assert_eq!(ignored.affected_rows, 0);
    assert_eq!(ignored.rows[0].values, vec![Value::Integer(5)]);

    exec_sql(&executor, "CREATE TABLE tags (id INT NOT NULL, name TEXT NOT NULL);")
        .expect("create tags");
    exec_sql(&executor, "CREATE INDEX idx_tags_name ON tags (name);").expect("non-unique index");
    exec_sql(&executor, "INSERT INTO tags VALUES (1, 'rust');").expect("insert tag");
    let inserted =
        exec_sql(&executor, "INSERT INTO tags VALUES (2, 'rust') ON CONFLICT DO NOTHING;")
            .expect("non-unique index does not conflict");
    assert_eq!(inserted.affected_rows, 1);
}

#[test]
fn multi_column_join_hash_sort_merge_and_analyze_work() {
    let executor = SqlExecutor::new(Catalog::new(), RowStore::new());
    exec_sql(
        &executor,
        "CREATE TABLE lefts (tenant INT NOT NULL, id INT NOT NULL, label TEXT NOT NULL);",
    )
    .expect("create lefts");
    exec_sql(
        &executor,
        "CREATE TABLE rights (tenant INT NOT NULL, id INT NOT NULL, note TEXT NOT NULL);",
    )
    .expect("create rights");
    exec_sql(&executor, "INSERT INTO lefts VALUES (1, 1, 'a'), (1, 2, 'b'), (2, 1, 'c');")
        .expect("insert lefts");
    exec_sql(&executor, "INSERT INTO rights VALUES (1, 1, 'hit'), (1, 3, 'miss'), (2, 1, 'hit2');")
        .expect("insert rights");

    let joined = exec_sql(
        &executor,
        "SELECT l.label, r.note FROM lefts l INNER JOIN rights r ON l.tenant = r.tenant AND l.id = r.id ORDER BY l.label;",
    )
    .expect("multi-column join");
    assert_eq!(joined.rows.len(), 2);
    assert_eq!(
        joined.rows[0].values,
        vec![Value::Text("a".to_string()), Value::Text("hit".to_string())]
    );
    assert_eq!(
        joined.rows[1].values,
        vec![Value::Text("c".to_string()), Value::Text("hit2".to_string())]
    );

    let analyzed = exec_sql(&executor, "ANALYZE;").expect("analyze");
    assert_eq!(analyzed.affected_rows, 2);

    let explain = exec_sql(&executor, "EXPLAIN QUERY PLAN SELECT * FROM lefts WHERE tenant = 1;")
        .expect("explain");
    assert!(matches!(explain.rows[0].values[2], Value::BigInt(rows) if rows > 0));

    exec_sql(&executor, "CREATE INDEX idx_lefts_tenant_id ON lefts (tenant, id);")
        .expect("left index");
    exec_sql(&executor, "CREATE INDEX idx_rights_tenant_id ON rights (tenant, id);")
        .expect("right index");
    let explain = exec_sql(
        &executor,
        "EXPLAIN QUERY PLAN SELECT * FROM lefts l INNER JOIN rights r ON l.tenant = r.tenant AND l.id = r.id;",
    )
    .expect("explain sort merge");
    assert!(
        matches!(&explain.rows[0].values[1], Value::Text(detail) if detail.contains("sort-merge"))
    );
}
