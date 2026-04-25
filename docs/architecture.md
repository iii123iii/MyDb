# Architecture

## Runtime Shape

`db-node` is the only binary target in the workspace. The Debian package installs that binary as the `mydb` command.

It has two modes:

- `mydb serve` or `db-node serve`: starts the TCP database server.
- `mydb shell` or `db-node shell`: starts a client shell that connects to a running server.

The server startup path is:

1. Load `NodeConfig` from environment variables.
2. Validate bind address, credentials, and TLS settings.
3. Initialize minimal observability logging.
4. Build an `Authenticator` from configured credentials.
5. Build a `DatabaseCoordinator` with on-disk storage rooted at `DB_DATA_DIR`.
6. Rebuild persisted index definitions into in-memory index structures before serving traffic.
7. Start `DatabaseServer` and accept TCP connections until shutdown.
8. Optionally start a localhost-only metrics and health HTTP listener when `DB_METRICS_ADDR` is set.

## Request Flow

For each client connection:

1. The client sends `ClientHello`.
2. The server replies with `ServerHello` and a generated session id.
3. The client sends `AuthRequest`.
4. The server validates credentials using `db-auth`.
5. The client can send `Ping`, `ExecuteSql`, `ExecuteSqlBatch`, `PrepareSql`, `ExecutePrepared`, or `ClosePrepared` frames.
6. SQL execution returns `ResultMeta`, `ResultChunk`, and `ResultComplete` frames.
7. Batch SQL execution repeats the result frames for each statement and finishes with `ResultBatchComplete`.

The Rust client in `db-client-core` implements the same handshake and frame sequence.

Prepared statements are stored on the server as parsed statements with `$1`, `$2`, ... placeholders. `ExecutePrepared` sends typed `db_types::Value` parameters, and the server binds those values into the parsed statement before planning; it does not perform SQL string substitution.

The built-in shell is a thin client over the same protocol. In addition to raw SQL, it supports local directives such as `\tables`, `\schema TABLE`, `\indexes [TABLE]`, and `\timing`.

## Storage Model

Persistent mode is enabled by `DatabaseCoordinator::with_storage`, which is what `db-node serve` uses.

Files created under `DB_DATA_DIR`:

- `catalog.meta`: table definitions persisted by `db-catalog`.
- `operations.log`: write-ahead log written by `db-wal`.
- `tables/*.pages`: page-backed table files written by `db-rowstore` through `db-buffer`.

Recovery behavior:

- The coordinator opens the catalog and page-backed row store from disk.
- If the row store is persistent, existing page files are treated as the source of table data.
- The WAL loader tolerates a torn tail and returns only committed statements.
- Page recovery applies committed page after-images and uncommitted before-images.
- WAL checkpointing compacts `operations.log` after page files are durable, preserving latest distributed transaction state records.
- Checkpointing takes an exclusive coordinator maintenance lock, so writers can see latency spikes during WAL compaction.

## Query Path

SQL handling flows through these stages:

1. `db-sql-parser` parses SQL text into engine-owned script and statement structures.
2. `db-coordinator` validates request shape, executes each statement in order, routes cluster-safe statements, and persists mutating SQL through `db-wal`. Public query APIs are async-first, and node-to-node RPCs run on the existing Tokio runtime instead of creating a runtime per request.
3. `db-planner` turns statements into physical plans with full-scan, empty-scan, equality-index, range-index, nested-loop, index-nested-loop, hash-join, and sort-merge join access paths.
4. `db-sql-executor` starts a transaction and executes the physical plan.
5. `db-catalog` resolves table and index metadata.
6. `db-rowstore` reads or writes versioned rows.
7. `db-index` provides in-memory B-tree indexes for equality and range lookups.
8. `db-txn` and `db-mvcc` provide transaction ids and row visibility rules.
9. `db-observability` records query and maintenance counters that feed the optional metrics endpoint.

Index metadata is persisted in `catalog.meta`, but index contents are in memory. On startup, after page recovery and catalog reconciliation, the coordinator rebuilds all cataloged indexes from visible rowstore data before accepting queries. During normal execution, inserts, updates, and deletes maintain affected index entries incrementally.

`db-txn` stores transaction state in a concurrent map and row visibility uses per-statement snapshots. The in-memory rowstore also uses per-table locks, so unrelated in-memory tables do not share one global row map lock.

When metrics are enabled, the HTTP listener serves `GET /health` with a simple `ok` response and `GET /metrics` with process counters such as connections, query totals, query errors, total query latency, checkpoints, and vacuums.

## Maintenance

`db-node serve` starts a background maintenance loop when `DB_MAINTENANCE_ENABLED=true`.

- Checkpointing skips WAL compaction if `operations.log` exceeds `DB_CHECKPOINT_MAX_WAL_BYTES`, avoiding a multi-GB in-memory decode under the writer lock.
- Vacuum removes MVCC versions from rolled-back inserts, clears rolled-back deletes, and prunes committed-deleted versions no active transaction can see.
- On-disk vacuum rewrites the vacuumed table file and reports removed row/version deltas for index cleanup.
- Vacuum remains `O(N)` for the table rewrite, but normal compaction prunes affected index entries incrementally instead of rebuilding every index. `DB_VACUUM_MIN_DEAD_ROWS` should be kept high enough to amortize this cost.

## Crate Status

Core crates actively used by the runnable path:

- `db-node`
- `db-config`
- `db-auth`
- `db-network`
- `db-coordinator`
- `db-sql-parser`
- `db-planner`
- `db-sql-executor`
- `db-catalog`
- `db-rowstore`
- `db-buffer`
- `db-wal`
- `db-recovery`
- `db-txn`
- `db-mvcc`
- `db-index`
- `db-observability`
- `db-client-core`
- `db-client-rust`
- `db-protocol`
- `db-protocol-codec`
- `db-common`
- `db-types`

Scaffolding or utility crates not currently wired into `db-node serve`:

- `db-replication`: quorum and replicated log primitives.
- `db-sharding`: shard assignment primitives used by coordinator routing, but not yet a complete standalone distributed data-management layer.

## Security and Exposure Limits

Current behavior intentionally restricts deployment:

- `DB_TLS_MODE=require` requires both certificate and key paths.
- Public binds require TLS.
- Default `admin` credentials are only allowed for the exact default local bind.

Even with TLS, this is still an early database implementation; expose it only in controlled development or test networks.
