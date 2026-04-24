# Rust Database Workspace

This workspace contains a small Rust database engine and client stack. The main runnable Cargo binary is `db-node`; the Linux Debian package installs the command as `mydb`.

The implementation currently supports:

- A custom TCP protocol with hello, auth, ping, and SQL execution frames.
- Username/password authentication with optional PBKDF2 password hashes.
- `CREATE TABLE`, `INSERT`, `SELECT`, `UPDATE`, and `DELETE`.
- Single-column `CREATE INDEX` with planner-selected equality and range scans.
- Persistent catalog, page-backed table storage, and a write-ahead operation log.
- WAL checkpointing and MVCC vacuum maintenance for persistent storage.
- A built-in shell for interactive or one-shot SQL execution.
- TLS client/server transport.
- Cluster-aware shard routing and remote shard execution.

The implementation currently does not support:

- A complete SQL planner for every SQL feature.
- Composite, unique, partial, or expression indexes.
- Full distributed transactions or fan-out result merging for every SQL form.
- Production-grade replication and replicated catalog consensus.

## Workspace Layout

- `crates/database/db-node`: runnable server and shell binary.
- `crates/database/db-network`: TCP server and protocol handling.
- `crates/database/db-coordinator`: SQL orchestration, recovery, and persistence wiring.
- `crates/database/db-sql-parser`: supported SQL parsing.
- `crates/database/db-sql-executor`: statement execution.
- `crates/database/db-rowstore`: in-memory and page-backed row storage with MVCC metadata.
- `crates/database/db-catalog`: table metadata persistence.
- `crates/database/db-wal`: write-ahead operation log.
- `crates/database/db-auth`: username/password authentication.
- `crates/shared`: shared Rust crates such as protocol, common types, and codecs.
- `sdks/rust/db-client-core` and `sdks/rust/db-client-rust`: Rust client API.
- `sdks/python/db-client-python`: Python client package.
- `sdks/node/db-client-node`: typed Node.js client package.
- `crates/database/db-integration-tests`: end-to-end network tests.

More detail: `docs/architecture.md`

## Requirements

Required:

- Rust toolchain with Cargo.
- A writable data directory if you want persistence.

Optional:

- Docker, only if you want container packaging.
- A process supervisor such as `systemd`, `nohup`, Task Scheduler, or NSSM.

## Local Development

Build the workspace:

```bash
cargo build
```

Run the server with defaults:

```bash
cargo run -p db-node -- serve
```

Defaults:

- `DB_BIND_ADDR=127.0.0.1:4400`
- `DB_SERVER_NAME=db-node`
- `DB_USERNAME=admin`
- `DB_PASSWORD=admin`
- `DB_PASSWORD_HASH` optional PBKDF2 hash in the format `pbkdf2_sha256$iterations$salt_b64$hash_b64`
- `DB_DATA_DIR=./data`
- `DB_TLS_MODE=disabled`
- `DB_NODE_ID=1`
- `DB_CLUSTER_NODES=` optional `id=host:port,...`
- `DB_MAINTENANCE_ENABLED=true`
- `DB_CHECKPOINT_INTERVAL_SECS=60`
- `DB_CHECKPOINT_WAL_BYTES=16777216`
- `DB_CHECKPOINT_MAX_WAL_BYTES=268435456`
- `DB_VACUUM_INTERVAL_SECS=60`
- `DB_VACUUM_MIN_DEAD_ROWS=1000`

Open the shell against the local server during development:

```bash
cargo run -p db-node -- shell
```

After installing the Debian package, use:

```bash
mydb shell
```

Run one statement without entering the interactive shell:

```bash
cargo run -p db-node -- shell --execute "SELECT * FROM users;"
```

Use custom credentials and storage:

```bash
DB_USERNAME=app DB_PASSWORD=secret DB_DATA_DIR=./var/db cargo run -p db-node -- serve
```

On PowerShell:

```powershell
$env:DB_USERNAME = "app"
$env:DB_PASSWORD = "secret"
$env:DB_DATA_DIR = ".\var\db"
cargo run -p db-node -- serve
```

## Shell Usage

Start interactive mode from an installed Debian package:

```bash
mydb shell
```

Supported shell commands:

- `\\q`, `quit`, `exit`: leave the shell.
- `\\help`: print help.
- SQL ending with `;`: execute one or more statements.

Useful flags:

- `--addr HOST:PORT`
- `--username USER`
- `--password PASS`
- `--execute SQL`
- `--tls-mode disabled|require`
- `--tls-ca-cert-path PATH`
- `--tls-server-name NAME`

`--tls-mode require` enables TLS when the server is configured with cert/key paths.

## SQL Support

Supported:

- `CREATE TABLE name (...);`
- `INSERT INTO table VALUES (...);`
- `INSERT INTO table VALUES (...), (...);`
- `INSERT INTO table (col1, col2) VALUES (...);`
- `SELECT * FROM table;`
- `SELECT col1, col2 FROM table WHERE ... LIMIT ...;`
- `SELECT ... ORDER BY ... OFFSET ... LIMIT ...;`
- `SELECT COUNT(*), SUM(...), MIN(...), MAX(...);`
- simple `INNER JOIN ... ON ...`
- `CREATE INDEX index_name ON table (column);`
- `UPDATE table SET col = value WHERE ...;`
- `DELETE FROM table WHERE ...;`

Current parser/executor limits:

- `ExecuteSql` returns one result set. `ExecuteSqlBatch`, the Rust client `execute_sql_batch`, the Python client `execute_sql_batch`, and the shell can execute multi-statement scripts and return multiple result sets.
- Joins are intentionally limited to simple inner joins.
- Indexes are non-unique, single-column, in-memory B-tree structures rebuilt from the rowstore on startup.
- `NULL` sorts first inside indexes, but equality predicates such as `WHERE col = NULL` return no rows.
- Low-cardinality indexes can hold large row-id vectors in memory; this implementation favors correctness over compact posting-list storage.
- `DELETE ORDER BY/LIMIT` is not supported.
- Distributed AVG merge is not supported for fan-out reads.

See `docs/sql-support.md` for the executable SQL support matrix.

## Configuration

See `docs/configuration.md` for required, optional, and currently ineffective settings.

## Deployment

See:

- `docs/deployment.md` for Linux and Windows server guidance.
- `Dockerfile` for container packaging.
- `docker-compose.example.yml` for a Linux host-network example.

Important deployment constraint:

- This build only accepts localhost binds. It is suitable for local development, CI, or host-local service usage, but not for public or cross-host access yet.

## Validation

The workspace includes unit tests and end-to-end integration tests. A typical focused validation command is:

```bash
cargo test -p db-node -p db-config -p db-integration-tests
```
