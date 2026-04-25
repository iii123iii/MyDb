# SQL Support

This document lists SQL forms that the engine accepts and executes. SQL that is not listed should be treated as unsupported and is rejected before execution.

## Executable Statements

| Area | Supported forms | Notes |
| --- | --- | --- |
| Create table | `CREATE TABLE name (...)` | Supports `INT`, `BIGINT`, `BOOLEAN`, text-like types, and additional stored type tags. `NOT NULL` is enforced for inserts with explicit column lists. |
| Drop table | `DROP TABLE name` and `DROP TABLE IF EXISTS name` | Removes the table definition, table rows, and index definitions for that table. |
| Create index | `CREATE INDEX name ON table (column)`, composite keys, `lower(text_column)`, and `UNIQUE` indexes | Equality and range filters can use the first key of an index. Unique composite and expression indexes are enforced on mutations. |
| Insert | `INSERT INTO table VALUES (...)`, multi-row `VALUES`, `RETURNING`, and `ON CONFLICT DO NOTHING` / `DO UPDATE SET ...` | Column lists are supported. `ON CONFLICT` handles primary-key and unique-index conflicts; a non-unique index does not create a conflict. Conflict-target validation is intentionally minimal. |
| Select | `SELECT *`, `DISTINCT`, column/expression projection, `WHERE`, subqueries, CTEs, set operations, `GROUP BY`, `HAVING`, `ORDER BY`, `OFFSET`, `LIMIT` | Filters support column/literal/expression comparisons, `IS NULL`, `IS NOT NULL`, `AND`, `OR`, scalar subqueries, and `WHERE col IN (SELECT ...)`. CTEs are non-recursive. |
| Aggregates | `COUNT`, `SUM`, `AVG`, `MIN`, `MAX` | Aggregate-only projections and grouped aggregate projections are supported. |
| Grouping | `SELECT col, COUNT(*) FROM table GROUP BY col HAVING COUNT(*) > 1` | Non-aggregate projected columns must appear in the `GROUP BY` list. `SELECT col FROM table GROUP BY col` is supported. `SELECT *` is allowed only when every projected column is grouped. |
| Joins | `INNER`, `LEFT OUTER`, `RIGHT OUTER`, `FULL OUTER`, and `CROSS JOIN` | Inner equality joins can use index nested-loop, hash-join, or sort-merge local plans. Outer joins, non-equality `ON` predicates, and left-deep correlated join predicates are supported with broader execution paths. Distributed joins are rejected unless they can execute locally. |
| Update | `UPDATE table SET col = expression WHERE ... RETURNING ...` | Assignments accept expressions over the current row. |
| Delete | `DELETE FROM table WHERE ... ORDER BY ... LIMIT ... RETURNING ...` | Ordering is by table columns before deletion. |
| Alter table | `ADD COLUMN`, `DROP COLUMN`, and `RENAME COLUMN` | `DROP COLUMN` rejects primary-key columns and columns referenced by indexes. Indexes are rebuilt after supported table rewrites. |
| Introspection | `SHOW TABLES`, `SHOW SCHEMA table`, and `SHOW INDEXES [table]` | Available through SQL and surfaced by shell shortcuts such as `\tables`, `\schema`, and `\indexes`. |
| Planning and stats | `EXPLAIN QUERY PLAN ...` and `ANALYZE [table]` | `EXPLAIN QUERY PLAN` returns planner details for supported statements. `ANALYZE` refreshes engine statistics used by planning. |
| Administration | `CHECKPOINT`, `VACUUM`, `BACKUP START ['path']`, `BACKUP STATUS`, `BACKUP FINISH`, `SHOW STORAGE STATUS`, `SHOW REPLICATION STATUS`, `SHOW COMPATIBILITY` | Operational statements execute through the coordinator and return result sets. |
| Prepared statements | `$1`, `$2`, ... placeholders in literal positions | Supported through client prepare/execute-prepared APIs. Values are bound as typed parameters before planning. |
| Batch scripts | Multiple supported statements separated by semicolons | Available through `ExecuteSqlBatch`, Rust `execute_sql_batch`, Python `execute_sql_batch`, Node `executeSqlBatch`, and the shell. |

## Unsupported Statements

Unsupported SQL is rejected with a clear error instead of being accepted as parse-only SQL. Examples include recursive CTEs, views, schemas, sequences, partial indexes, expression indexes beyond `lower(text_column)`, broad built-in function coverage, and advanced grouping features such as `GROUP BY ALL`, grouping sets, rollups, or cubes.

## Index Semantics

- Index definitions are persisted, and B-tree contents are persisted as checksummed snapshots when index durability is in snapshot mode.
- Normal writes use dirty markers instead of rewriting full snapshots. Explicit/background checkpoints, backup, vacuum rebuilds, and startup fallback recovery write full snapshots only for dirty indexes.
- Startup loads clean index snapshots when possible and falls back to rebuilding missing, dirty-marked, corrupt, or incompatible snapshots from visible table rows.
- Inserts, updates, and deletes maintain affected index entries incrementally during normal execution.
- Vacuum prunes affected index entries incrementally during normal compaction; full index rebuild remains available only as recovery/admin behavior.
- Composite keys are stored in declared order. Planner access paths currently use the first key for equality/range scans.
- Expression indexes currently support `lower(text_column)`.
- `NULL` sorts first in index order.
- `IS NULL` and `IS NOT NULL` are supported for null checks. Equality predicates against `NULL`, such as `WHERE col = NULL`, return no rows.
- Low-cardinality indexes can create large in-memory row-id vectors in this implementation.

## Shell Shortcuts

The interactive shell also exposes convenience commands on top of the SQL surface:

- `\tables`
- `\schema TABLE`
- `\indexes [TABLE]`
- `\timing`
- `\r` or `\reset`
- `\q`

## Compatibility

The database is not released and on-disk/client wire compatibility is not guaranteed across development builds. Existing single-statement SQL continues to work through `ExecuteSql` and client `execute_sql` calls for the current protocol version.

`SHOW COMPATIBILITY` reports the current development format versions for storage, WAL, index snapshots, backup manifests, and wire protocol.
