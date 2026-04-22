# Architecture

## Runtime Shape

`db-node` is the only binary target in the workspace.

It has two modes:

- `db-node serve`: starts the TCP database server.
- `db-node shell`: starts a client shell that connects to a running server.

The server startup path is:

1. Load `NodeConfig` from environment variables.
2. Validate bind address, credentials, and TLS settings.
3. Initialize minimal observability logging.
4. Build an `Authenticator` from configured credentials.
5. Build a `DatabaseCoordinator` with on-disk storage rooted at `DB_DATA_DIR`.
6. Start `DatabaseServer` and accept TCP connections until shutdown.

## Request Flow

For each client connection:

1. The client sends `ClientHello`.
2. The server replies with `ServerHello` and a generated session id.
3. The client sends `AuthRequest`.
4. The server validates credentials using `db-auth`.
5. The client can send `Ping`, `ExecuteSql`, or `ExecuteSqlBatch` frames.
6. SQL execution returns `ResultMeta`, `ResultChunk`, and `ResultComplete` frames.
7. Batch SQL execution repeats the result frames for each statement and finishes with `ResultBatchComplete`.

The Rust client in `db-client-core` implements the same handshake and frame sequence.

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
- The recovery crate is currently a thin wrapper around WAL statement loading.

## Query Path

SQL handling flows through these stages:

1. `db-sql-parser` parses SQL text into engine-owned script and statement structures.
2. `db-coordinator` validates request shape, executes each statement in order, routes cluster-safe statements, and persists mutating SQL through `db-wal`.
3. `db-sql-executor` starts a transaction and dispatches executable statements.
4. `db-catalog` resolves table metadata.
5. `db-rowstore` reads or writes versioned rows.
6. `db-index` accelerates equality lookups on the first column when an index exists.
7. `db-txn` and `db-mvcc` provide transaction ids and row visibility rules.

## Crate Status

Core crates actively used by the runnable path:

- `db-node`
- `db-config`
- `db-auth`
- `db-network`
- `db-coordinator`
- `db-sql-parser`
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
- `db-sharding`: hash-based shard assignment primitives.

## Security and Exposure Limits

Current behavior intentionally restricts deployment:

- `DB_TLS_MODE=require` fails validation.
- Supplying TLS cert or key paths fails validation.
- Non-localhost binds fail validation.

As a result, the current server should be treated as a localhost-only service until transport security is implemented.
