# SQL Support

This document lists SQL forms that the engine accepts and executes. SQL that is not listed should be treated as unsupported and is rejected before execution.

## Executable Statements

| Area | Supported forms | Notes |
| --- | --- | --- |
| Create table | `CREATE TABLE name (...)` | Supports `INT`, `BIGINT`, `BOOLEAN`, text-like types, and additional stored type tags. `NOT NULL` is enforced for inserts with explicit column lists. |
| Create index | `CREATE INDEX name ON table (column)` | Non-unique, single-column B-tree indexes. Equality and range filters can use indexes. |
| Insert | `INSERT INTO table VALUES (...)` and `INSERT INTO table VALUES (...), (...)` | Column lists are supported. Multi-row `VALUES` batches execute as one statement. |
| Select | `SELECT *`, column projection, `WHERE`, `ORDER BY`, `OFFSET`, `LIMIT` | Filters support column-to-literal comparisons with `AND` and `OR`. |
| Aggregates | `COUNT`, `SUM`, `AVG`, `MIN`, `MAX` | Aggregate-only projections are supported. |
| Joins | Simple `INNER JOIN ... ON left_col = right_col` | Distributed inner joins are rejected unless they can execute locally. |
| Update | `UPDATE table SET col = literal WHERE ...` | Assignments currently accept literal values. |
| Delete | `DELETE FROM table WHERE ...` | `DELETE ORDER BY` and `DELETE LIMIT` are not supported. |
| Batch scripts | Multiple supported statements separated by semicolons | Available through `ExecuteSqlBatch`, Rust `execute_sql_batch`, Python `execute_sql_batch`, and the shell. |

## Unsupported Statements

Unsupported SQL is rejected with a clear error instead of being accepted as parse-only SQL. Examples include advanced joins, subqueries, set operations, full transaction scripts, views, schemas, sequences, table alteration, unique indexes, partial indexes, expression indexes, and multi-column indexes.

## Index Semantics

- Index definitions are persisted, while B-tree contents are rebuilt from table rows on startup.
- `NULL` sorts first in index order.
- Equality predicates against `NULL`, such as `WHERE col = NULL`, return no rows.
- Low-cardinality indexes can create large in-memory row-id vectors in this implementation.

## Compatibility

Existing single-statement SQL continues to work through `ExecuteSql` and client `execute_sql` calls. Existing catalog, row, and WAL files remain readable.
