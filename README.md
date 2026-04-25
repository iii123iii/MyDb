# Rust Database Workspace

This workspace contains a small Rust database engine and client stack. The main runnable Cargo binary is `db-node`; the Linux Debian package installs the command as `mydb`.

The implementation currently supports:

- A custom TCP protocol with hello, auth, ping, and SQL execution frames.
- Username/password authentication with optional PBKDF2 password hashes.
- `CREATE TABLE`, `DROP TABLE`, `INSERT`, `SELECT`, `UPDATE`, `DELETE`, and common PostgreSQL-style extensions such as `RETURNING`, non-recursive CTEs, set operations, and `ON CONFLICT`.
- Primary-key indexes plus secondary `CREATE INDEX` support for single-column, composite, and `lower(text)` expression keys.
- Prepared statements over the TCP protocol with typed parameter binding.
- Persistent catalog, page-backed table storage, and a write-ahead operation log.
- Persistent index snapshots with checksum validation and fallback rebuild.
- WAL checkpointing and MVCC vacuum maintenance for persistent storage.
- A built-in shell for interactive or one-shot SQL execution.
- TLS client/server transport.
- Cluster-aware shard routing and remote shard execution.

The implementation currently does not support:

- A complete SQL planner for every SQL feature.
- Partial indexes and broad expression-index function coverage.
- Full distributed transactions or fan-out result merging for every SQL form.
- Production-grade replication and replicated catalog consensus.

## Workspace Layout

- `crates/database/db-node`: runnable server and shell binary.
- `crates/database/db-auth`: username/password authentication.
- `crates/database/db-buffer`: page-buffer management for persisted storage.
- `crates/database/db-catalog`: table metadata persistence.
- `crates/database/db-config`: environment-driven server configuration.
- `crates/database/db-coordinator`: SQL orchestration, recovery, and persistence wiring.
- `crates/database/db-index`: index maintenance and lookup helpers.
- `crates/database/db-mvcc`: transaction visibility and vacuum primitives.
- `crates/database/db-network`: TCP server and protocol handling.
- `crates/database/db-observability`: logging and tracing setup.
- `crates/database/db-planner`: logical planning for supported SQL statements.
- `crates/database/db-recovery`: checkpoint and startup recovery flow.
- `crates/database/db-replication`: replication-oriented protocol and state scaffolding.
- `crates/database/db-rowstore`: in-memory and page-backed row storage with MVCC metadata.
- `crates/database/db-sharding`: shard routing and remote execution support.
- `crates/database/db-sql-executor`: statement execution.
- `crates/database/db-sql-parser`: supported SQL parsing.
- `crates/database/db-txn`: transaction state and coordination helpers.
- `crates/database/db-wal`: write-ahead operation log.
- `crates/shared/db-common`, `db-protocol`, `db-protocol-codec`, and `db-types`: shared types, framing, codecs, and helpers.
- `sdks/rust/db-client-core` and `sdks/rust/db-client-rust`: Rust client API.
- `sdks/python/db-client-python`: Python client package.
- `sdks/node/db-client-node`: typed Node.js client package.
- `crates/database/db-integration-tests`: end-to-end network tests.
- `dist/`: packaged build artifacts such as the Debian package output.

More detail: `docs/architecture.md`

## Requirements

Required:

- Rust toolchain with Cargo.
- A writable data directory if you want persistence.

Optional:

- Docker, only if you want container packaging.
- A process supervisor such as `systemd`, `nohup`, Task Scheduler, or NSSM.
- Node.js 18+ if you want to build the Node SDK locally.
- Python 3.10+ if you want to install or test the Python SDK locally.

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
- `DB_TLS_CERT_PATH=` required when `DB_TLS_MODE=require`
- `DB_TLS_KEY_PATH=` required when `DB_TLS_MODE=require`
- `DB_NODE_ID=1`
- `DB_CLUSTER_NODES=` optional `id=host:port,...`
- `DB_MAINTENANCE_ENABLED=true`
- `DB_CHECKPOINT_INTERVAL_SECS=60`
- `DB_CHECKPOINT_WAL_BYTES=16777216`
- `DB_CHECKPOINT_MAX_WAL_BYTES=268435456`
- `DB_INDEX_DURABILITY=snapshot`
- `DB_INDEX_DIR=` optional override; defaults to `DB_DATA_DIR/indexes`
- `DB_INDEX_CHECKPOINT_INTERVAL_SECS=60`
- `DB_INDEX_MAX_REPLAY_BYTES=268435456`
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
- `clear`, `cls`, `\\clear`, `\\cls`: clear the terminal.
- `\\r`, `\\reset`: clear a pending continued statement.
- Arrow keys support editing and command history in the interactive prompt.
- SQL on one line executes with or without a trailing `;`.
- SQL ending with `;`: execute continued or multi-statement input.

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
- `SELECT col, COUNT(*) FROM table GROUP BY col;`
- `SELECT col, COUNT(*) FROM table GROUP BY col HAVING COUNT(*) > 1;`
- `WITH name AS (SELECT ...) SELECT ...;`
- `SELECT ... UNION|INTERSECT|EXCEPT SELECT ...;`
- scalar subqueries and `WHERE col IN (SELECT ...)`
- simple `INNER JOIN ... ON ...`
- `CREATE INDEX index_name ON table (column);`
- `CREATE UNIQUE INDEX index_name ON table (column, lower(other_column));`
- `DROP TABLE table;`
- `DROP TABLE IF EXISTS table;`
- `ALTER TABLE table ADD COLUMN col type DEFAULT value;`
- `ALTER TABLE table DROP COLUMN col;`
- `ALTER TABLE table RENAME COLUMN old TO new;`
- `UPDATE table SET col = expression WHERE ... RETURNING ...;`
- `DELETE FROM table WHERE ... ORDER BY col LIMIT n RETURNING ...;`
- `INSERT INTO table VALUES (...) ON CONFLICT DO NOTHING|DO UPDATE SET ...;`
- prepared statements using `$1`, `$2`, ... placeholders through client APIs.

Current parser/executor limits:

- `ExecuteSql` returns one result set. `ExecuteSqlBatch`, the Rust client `execute_sql_batch`, the Python client `execute_sql_batch`, and the shell can execute multi-statement scripts and return multiple result sets.
- Joins are intentionally limited to simple inner joins.
- `GROUP BY` supports column expressions, aggregate projections, and `HAVING`; projected non-aggregate columns must appear in the `GROUP BY` list. `SELECT *` with `GROUP BY` works when every projected column is grouped.
- Non-recursive CTEs, scalar subqueries, `IN` subqueries, and set operations are supported without recursive CTE optimization or broad subquery planning.
- Indexes are in-memory B-tree structures with persisted metadata and checkpoint-driven durable snapshots under `DB_DATA_DIR/indexes` by default. Normal writes create small dirty markers instead of rewriting full snapshots; `CHECKPOINT`, maintenance, backup, and recovery paths write full snapshots only for dirty indexes.
- `NULL` sorts first inside indexes, but equality predicates such as `WHERE col = NULL` return no rows.
- Low-cardinality indexes can hold large row-id vectors in memory; this implementation favors correctness over compact posting-list storage.
- `ALTER TABLE DROP COLUMN` rejects primary-key columns and columns referenced by indexes.
- `ON CONFLICT DO NOTHING` and `DO UPDATE` are supported for unique conflicts; conflict-target validation is intentionally minimal.
- Distributed AVG merge is not supported for fan-out reads.
- Prepared statements bind typed values into the parsed statement before planning; parameters are not rendered back into SQL strings.

See `docs/sql-support.md` for the executable SQL support matrix.

## Configuration

See `docs/configuration.md` for required and optional settings.

## Deployment

See:

- `docs/deployment.md` for Linux and Windows server guidance.
- `Dockerfile` for container packaging.
- `docker-compose.example.yml` for a Linux host-network example.

The Compose file is named `.example` because it is a template, not a
one-size-fits-all deployment file. It contains placeholder credentials and uses
Linux host networking for localhost development. Copy it to
`docker-compose.yml`, adjust the credentials, data directory, bind address, and
TLS settings for your environment, then run it with Docker Compose.

Important deployment constraints:

- Localhost binds work with or without TLS.
- Public or cross-host binds require `DB_TLS_MODE=require` plus server certificate/key paths.
- Default `admin` credentials are only allowed for the exact default local bind.

## Adding Database Nodes

Each server process has one local node id and an optional list of remote nodes:

- Set `DB_NODE_ID` to a unique integer on each node.
- Set `DB_CLUSTER_NODES` to the same comma-separated cluster map on every node,
  using `id=host:port` entries.
- Give each node its own `DB_DATA_DIR`; do not share one data directory between
  processes.
- Replication status exposes role, term, commit index, applied index, quorum
  health, and log length, but automated failover/consensus is still
  experimental rather than production-grade HA.
- For nodes on different hosts, enable TLS because public or cross-host binds
  require `DB_TLS_MODE=require`.

Example three-node local test setup:

```bash
# node 1
DB_NODE_ID=1 \
DB_BIND_ADDR=127.0.0.1:4400 \
DB_DATA_DIR=./data/node1 \
DB_CLUSTER_NODES=1=127.0.0.1:4400,2=127.0.0.1:4401,3=127.0.0.1:4402 \
cargo run -p db-node -- serve

# node 2
DB_NODE_ID=2 \
DB_BIND_ADDR=127.0.0.1:4401 \
DB_DATA_DIR=./data/node2 \
DB_CLUSTER_NODES=1=127.0.0.1:4400,2=127.0.0.1:4401,3=127.0.0.1:4402 \
cargo run -p db-node -- serve

# node 3
DB_NODE_ID=3 \
DB_BIND_ADDR=127.0.0.1:4402 \
DB_DATA_DIR=./data/node3 \
DB_CLUSTER_NODES=1=127.0.0.1:4400,2=127.0.0.1:4401,3=127.0.0.1:4402 \
cargo run -p db-node -- serve
```

With Docker Compose, add one service per node. Each service needs a unique
`DB_NODE_ID`, unique bind port, unique volume, and the full shared
`DB_CLUSTER_NODES` map.

## Validation

The workspace includes unit tests and end-to-end integration tests. A typical focused validation command is:

```bash
cargo test -p db-node -p db-config -p db-integration-tests
```

For storage/recovery work, include the index and coordinator suites:

```bash
cargo test -p db-index -p db-coordinator
```

SDK-specific validation:

```bash
cd sdks/node/db-client-node && npm install && npm run typecheck
cd sdks/python/db-client-python && python -m pip install -e .
```
