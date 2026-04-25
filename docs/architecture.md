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
6. Load persisted index snapshots, falling back to per-index rebuilds for missing or invalid snapshots.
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
- `indexes/*.idx`: checksummed B-tree index snapshots written by `db-index`.
- `indexes/*.dirty`: small dirty markers showing that a snapshot must not be trusted until the next index checkpoint.

Recovery behavior:

- The coordinator opens the catalog and page-backed row store from disk.
- If the row store is persistent, existing page files are treated as the source of table data.
- The WAL loader tolerates a torn tail and returns only committed statements.
- Page recovery applies committed page after-images and uncommitted before-images.
- Index recovery loads checksummed index snapshots after page recovery and falls back to rebuilding individual indexes from visible rowstore data when snapshots are missing, dirty-marked, corrupt, or incompatible.
- WAL checkpointing compacts `operations.log` after page files are durable, preserving latest distributed transaction state records.
- Checkpointing takes an exclusive coordinator maintenance lock, so writers can see latency spikes during WAL compaction.
- Disk artifacts report explicit development format versions through `SHOW COMPATIBILITY`. Stable cross-build compatibility is still not guaranteed until a future stable format declaration.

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

Index metadata is persisted in `catalog.meta`, and index contents are snapshotted under `DB_DATA_DIR/indexes` when index durability is enabled. Normal inserts, updates, and deletes maintain affected in-memory index entries incrementally and write tiny dirty markers before table mutations. Full index snapshots are written only by index checkpoint paths: explicit `CHECKPOINT`, background maintenance, startup fallback rebuild, vacuum rebuild, and `BACKUP START`.

`db-txn` stores transaction state in a concurrent map and row visibility uses per-statement snapshots. The in-memory rowstore also uses per-table locks, so unrelated in-memory tables do not share one global row map lock.

When metrics are enabled, the HTTP listener serves `GET /health` with a simple `ok` response and `GET /metrics` with process counters such as connections, query totals, query errors, total query latency, checkpoints, vacuums, WAL bytes, recovery latency, index load/rebuild latency, index recovery errors, and backups.

## Maintenance

`db-node serve` starts a background maintenance loop when `DB_MAINTENANCE_ENABLED=true`.

- Checkpointing skips WAL compaction if `operations.log` exceeds `DB_CHECKPOINT_MAX_WAL_BYTES`, avoiding a multi-GB in-memory decode under the writer lock.
- `DB_WAL_OVERSIZE_POLICY=force` allows operators to force checkpoint compaction above that cap; `skip` and `warn` preserve the latency-protection behavior.
- Vacuum removes MVCC versions from rolled-back inserts, clears rolled-back deletes, and prunes committed-deleted versions no active transaction can see.
- On-disk vacuum rewrites the vacuumed table file and reports removed row/version deltas for index cleanup.
- Vacuum remains `O(N)` for the table rewrite, but normal compaction prunes affected index entries incrementally instead of rebuilding every index. `DB_VACUUM_MIN_DEAD_ROWS` should be kept high enough to amortize this cost.
- Index checkpointing writes full snapshots only for dirty indexes, then removes their dirty markers after the snapshot is durable. A crash before marker removal intentionally causes a safe index rebuild on restart.

Administrative SQL exposes `CHECKPOINT`, `VACUUM`, `BACKUP START`, `BACKUP STATUS`, `BACKUP FINISH`, `SHOW STORAGE STATUS`, `SHOW REPLICATION STATUS`, and `SHOW COMPATIBILITY`.

`BACKUP START ['path']` currently performs a synchronous manifest-backed data-directory snapshot while holding the coordinator maintenance lock. The backup includes catalog, WAL, table pages, index snapshots, and a manifest. This gives operators a consistent online backup primitive, but it is not yet an incremental or streaming backup system.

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

Partially wired distributed primitives:

- `db-replication`: quorum and replicated log metadata used by coordinator routing/status; full automated consensus and failover are still experimental.
- `db-sharding`: shard assignment primitives used by coordinator routing, but not yet a complete standalone distributed data-management layer.

## Security and Exposure Limits

Current behavior intentionally restricts deployment:

- `DB_TLS_MODE=require` requires both certificate and key paths.
- Public binds require TLS.
- Default `admin` credentials are only allowed for the exact default local bind.

Even with TLS, this is still an early database implementation; expose it only in controlled development or test networks.
