# Configuration

## Server Configuration

`mydb serve` reads these environment variables when installed from the Debian package. The development binary `db-node serve` reads the same variables.

| Variable | Required | Default | Current behavior |
| --- | --- | --- | --- |
| `DB_BIND_ADDR` | No | `127.0.0.1:4400` | Must remain localhost in this build. Public binds are rejected. |
| `DB_SERVER_NAME` | No | `db-node` | Reported in server hello and startup log output. |
| `DB_USERNAME` | No | `admin` | Used for simple username/password auth. |
| `DB_PASSWORD` | No | `admin` | Used for simple username/password auth. |
| `DB_DATA_DIR` | No | `./data` | Root directory for `catalog.meta`, `operations.log`, and `tables/`. |
| `DB_MAINTENANCE_ENABLED` | No | `true` | Enables background checkpoint/vacuum maintenance in `db-node serve`. |
| `DB_CHECKPOINT_INTERVAL_SECS` | No | `60` | Background checkpoint loop interval. |
| `DB_CHECKPOINT_WAL_BYTES` | No | `16777216` | Intended WAL size threshold for checkpointing. |
| `DB_CHECKPOINT_MAX_WAL_BYTES` | No | `268435456` | Safety cap; checkpointing skips compaction above this size to avoid long writer stalls. |
| `DB_VACUUM_INTERVAL_SECS` | No | `60` | Background MVCC vacuum loop interval. |
| `DB_VACUUM_MIN_DEAD_ROWS` | No | `1000` | Minimum dead rows used to amortize vacuum/index rebuild cost. |
| `DB_TLS_MODE` | No | `disabled` | `require` is parsed but rejected at validation time. |
| `DB_TLS_ENABLED` | No | unset | Legacy boolean fallback for TLS mode parsing. True values also lead to rejection. |
| `DB_TLS_CERT_PATH` | No | unset | Rejected if set because TLS transport is not implemented. |
| `DB_TLS_KEY_PATH` | No | unset | Rejected if set because TLS transport is not implemented. |

## Shell Configuration

`mydb shell` uses these defaults when flags are not supplied. The development binary `db-node shell` reads the same variables.

| Variable | Required | Default | Notes |
| --- | --- | --- | --- |
| `DB_SHELL_ADDR` | No | `127.0.0.1:4400` | Default remote address for the shell. |
| `DB_USERNAME` | No | `admin` | Shell login username. |
| `DB_PASSWORD` | No | `admin` | Shell login password. |
| `DB_TLS_MODE` | No | `disabled` | `require` is currently rejected by shell validation. |
| `DB_TLS_ENABLED` | No | unset | Legacy TLS fallback, also rejected when true. |

Command-line flags override shell environment values:

- `--addr`
- `--username`
- `--password`
- `--execute` or `-e`
- `--tls-mode`

## What Is Required vs Optional

Required for a practical persistent deployment:

- Rust and Cargo, or a prebuilt `db-node` binary.
- A writable `DB_DATA_DIR`.
- Non-default credentials if you change the bind address away from the exact default local address.

Optional:

- `DB_SERVER_NAME`
- Docker packaging
- A process supervisor

Present but not currently usable:

- TLS-related settings
- Public network exposure

## Data Directory Contents

When persistence is enabled through normal `db-node serve` startup, expect:

- `DB_DATA_DIR/catalog.meta`
- `DB_DATA_DIR/operations.log`
- `DB_DATA_DIR/tables/<table>.pages`

Back up the entire data directory together rather than copying individual files independently.

Background maintenance rewrites `operations.log` during checkpointing and may rewrite `tables/*.pages` during vacuum. Both operations take coordinator locks and can temporarily delay writes.

## SQL Execution Shape

Configuration does not select a SQL dialect. The server exposes the same generic SQL parser and executor in all modes.

Use single-statement execution when one result set is expected. Use batch execution from the Rust or Python clients, or the shell, when a script contains multiple statements and multiple result sets are expected.
