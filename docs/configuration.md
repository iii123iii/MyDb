# Configuration

## Server Configuration

`mydb serve` reads these environment variables when installed from the Debian package. The development binary `db-node serve` reads the same variables.

| Variable | Required | Default | Current behavior |
| --- | --- | --- | --- |
| `DB_BIND_ADDR` | No | `127.0.0.1:4400` | Public binds are allowed only when TLS is required. |
| `DB_NODE_ID` | No | `1` | Local node id used by shard routing and replication metadata. |
| `DB_SERVER_NAME` | No | `db-node` | Reported in server hello and startup log output. |
| `DB_USERNAME` | No | `admin` | Used for simple username/password auth. |
| `DB_PASSWORD` | No | `admin` | Used for simple username/password auth. |
| `DB_PASSWORD_HASH` | No | unset | Optional PBKDF2 password hash in the format `pbkdf2_sha256$iterations$salt_b64$hash_b64`. When present, server auth uses the hash instead of the plaintext password. |
| `DB_DATA_DIR` | No | `./data` | Root directory for `catalog.meta`, `operations.log`, `tables/`, and default `indexes/`. |
| `DB_MAINTENANCE_ENABLED` | No | `true` | Enables background checkpoint/vacuum maintenance in `db-node serve`. |
| `DB_CHECKPOINT_INTERVAL_SECS` | No | `60` | Background checkpoint loop interval. |
| `DB_CHECKPOINT_WAL_BYTES` | No | `16777216` | Intended WAL size threshold for checkpointing. |
| `DB_CHECKPOINT_MAX_WAL_BYTES` | No | `268435456` | Safety cap; checkpointing skips compaction above this size to avoid long writer stalls. |
| `DB_WAL_OVERSIZE_POLICY` | No | `skip` | `skip`, `warn`, or `force` when WAL exceeds the max checkpoint size. `force` allows explicit high-latency compaction. |
| `DB_MAINTENANCE_WORK_BUDGET_ROWS` | No | `10000` | Reserved work-budget knob for incremental maintenance rollouts. |
| `DB_VACUUM_INTERVAL_SECS` | No | `60` | Background MVCC vacuum loop interval. |
| `DB_VACUUM_MIN_DEAD_ROWS` | No | `1000` | Minimum dead rows used to amortize vacuum cost. |
| `DB_INDEX_DURABILITY` | No | `snapshot` | `snapshot` persists checksummed index snapshots; `memory`, `off`, or `disabled` keeps startup rebuild behavior. |
| `DB_INDEX_DIR` | No | unset | Optional index snapshot directory override. When unset, snapshots live under `DB_DATA_DIR/indexes`. |
| `DB_INDEX_CHECKPOINT_INTERVAL_SECS` | No | `60` | Background maintenance interval input for dirty-index checkpointing. The maintenance loop wakes at the minimum of checkpoint, vacuum, and index checkpoint intervals. |
| `DB_INDEX_MAX_REPLAY_BYTES` | No | `268435456` | Reserved replay cap for future incremental index WAL replay. Snapshot mode does not currently replay index deltas. |
| `DB_TLS_MODE` | No | `disabled` | Set to `require` to enable server TLS. |
| `DB_TLS_ENABLED` | No | unset | Legacy boolean fallback for TLS mode parsing. True values map to TLS required. |
| `DB_TLS_CERT_PATH` | Required when TLS is required | unset | PEM certificate chain used by the server. |
| `DB_TLS_KEY_PATH` | Required when TLS is required | unset | PEM private key used by the server. |
| `DB_TLS_CA_CERT_PATH` | Required for client cert auth | unset | CA certificate path used for hardened TLS policy validation. |
| `DB_TLS_CLIENT_AUTH` | No | `disabled` | Reserved client certificate policy: `disabled`, `optional`, or `require`. |
| `DB_TLS_CERT_RELOAD_INTERVAL_SECS` | No | `300` | Reserved certificate reload polling interval for rotation support. |
| `DB_CLUSTER_NODES` | No | unset | Optional comma-separated `id=host:port` entries for remote node routing. |
| `DB_METRICS_ADDR` | No | unset | Optional localhost-only metrics/health HTTP bind address. Serves `GET /health` and `GET /metrics`. |

## Shell Configuration

`mydb shell` uses these defaults when flags are not supplied. The development binary `db-node shell` reads the same variables.

| Variable | Required | Default | Notes |
| --- | --- | --- | --- |
| `DB_SHELL_ADDR` | No | `127.0.0.1:4400` | Default remote address for the shell. |
| `DB_USERNAME` | No | `admin` | Shell login username. |
| `DB_PASSWORD` | No | `admin` | Shell login password. |
| `DB_TLS_MODE` | No | `disabled` | `require` makes the shell use TLS. |
| `DB_TLS_ENABLED` | No | unset | Legacy TLS fallback. |
| `DB_TLS_CA_CERT_PATH` | Required when shell TLS is required | unset | CA certificate used by the shell/client to verify the server. |
| `DB_TLS_SERVER_NAME` | No | host from address | Optional TLS server name override. |

Command-line flags override shell environment values:

- `--addr`
- `--username`
- `--password`
- `--execute` or `-e`
- `--tls-mode`
- `--tls-ca-cert-path`
- `--tls-server-name`

## What Is Required vs Optional

Required for a practical persistent deployment:

- Rust and Cargo, or a prebuilt `db-node` binary.
- A writable `DB_DATA_DIR`.
- Non-default credentials if you change the bind address away from the exact default local address.
- TLS certificate and key paths if you expose the server beyond localhost.

Optional:

- `DB_SERVER_NAME`
- Docker packaging
- A process supervisor

Rejected configuration:

- Cross-host/public exposure without TLS

## Data Directory Contents

When persistence is enabled through normal `db-node serve` startup, expect:

- `DB_DATA_DIR/catalog.meta`
- `DB_DATA_DIR/operations.log`
- `DB_DATA_DIR/tables/<table>.pages`
- `DB_DATA_DIR/indexes/<table>__<index>.idx` unless `DB_INDEX_DIR` overrides the location
- `DB_DATA_DIR/indexes/<table>__<index>.dirty` while an index has uncheckpointed in-memory changes

Back up the entire data directory together rather than copying individual files independently.

Background maintenance rewrites `operations.log` during checkpointing and may rewrite `tables/*.pages` during vacuum. Both operations take coordinator locks and can temporarily delay writes. Vacuum prunes affected index entries incrementally during normal compaction.

Index snapshots are versioned and checksummed. Normal writes create or retain small dirty markers instead of rewriting full snapshots. Explicit `CHECKPOINT`, background maintenance, vacuum rebuilds, backup, and startup fallback rebuilds write full snapshots for dirty indexes and remove the markers after the snapshots are durable. Startup loads clean snapshots after page recovery; if a snapshot is missing, dirty-marked, corrupt, or incompatible, only that index falls back to a rowstore rebuild and a new snapshot is written.

If `DB_METRICS_ADDR` is set, the process also exposes:

- `GET /health`: simple readiness-style `ok` response
- `GET /metrics`: plain-text counters for connections, queries, errors, total latency, checkpoints, vacuums, WAL size, WAL oversize events, maintenance latency, recovery latency, index load/rebuild latency, index checkpoint bytes/count, index recovery errors, and backups

## Administrative SQL

The coordinator now accepts these operational statements:

- `CHECKPOINT`
- `VACUUM`
- `BACKUP START ['path']`
- `BACKUP STATUS`
- `BACKUP FINISH`
- `SHOW STORAGE STATUS`
- `SHOW REPLICATION STATUS`
- `SHOW COMPATIBILITY`

`BACKUP START` creates a manifest-backed copy of `catalog.meta`, `operations.log`, `tables/*.pages`, and `indexes/*.idx` under the requested path, or under `DB_DATA_DIR/backups/backup-<timestamp>` when no path is provided.

`SHOW STORAGE STATUS` reports index format, index recovery mode, loaded snapshots, persisted snapshots, fallback rebuilds, dirty-marker rebuilds, index checkpoints, pending dirty indexes, and recovery errors. `SHOW REPLICATION STATUS` reports role, term, leader id, quorum health, commit index, applied index, and log entries per replica group.

## SQL Execution Shape

Configuration does not select a SQL dialect. The server exposes the same generic SQL parser and executor in all modes.

Use single-statement execution when one result set is expected. Use batch execution from the Rust, Python, or Node clients, or the shell, when a script contains multiple statements and multiple result sets are expected.
