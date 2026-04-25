# Deployment

## Current Deployment Envelope

This build is primarily intended for local development and controlled test deployments.

Network exposure rules:

- Localhost binds work with or without TLS.
- Public or cross-host binds require `DB_TLS_MODE=require` plus certificate and key paths.
- The default `admin`/`admin` credentials are allowed only for the exact default local bind.

The safest deployment shape today is:

- Run `mydb serve` from the Debian package, or `db-node serve` from a direct development build.
- Bind to `127.0.0.1:4400` or another localhost port unless you are deliberately testing TLS.
- Use the shell or another local process on the same machine to connect.

## Debian Package

The Debian package installs the command as `mydb`, creates the service user, and creates these directories automatically:

- `/etc/mydb`
- `/var/lib/mydb`
- `/var/log/mydb`
- `/run/mydb`

Build the package on a Debian/Ubuntu machine:

```bash
sudo apt update
sudo apt install -y build-essential curl pkg-config libssl-dev dpkg-dev
curl https://sh.rustup.rs -sSf | sh
source "$HOME/.cargo/env"
rustup update stable
bash scripts/build-deb.sh
```

This workspace requires Cargo 1.85 or newer because it uses Rust 2024 edition and Cargo resolver 3. If `cargo --version` still shows an older system Cargo, run `export PATH="$HOME/.cargo/bin:$PATH"` before building.

The package is written to `dist/mydb_0.1.0_<arch>.deb`. Install it with:

```bash
cd dist
sudo apt install ./mydb_0.1.0_amd64.deb
```

The package ships:

- `/usr/bin/mydb`
- `/etc/mydb/mydb.env`
- `/lib/systemd/system/mydb.service`

On install, the package reloads `systemd`, enables `mydb.service`, and tries to start it automatically. In non-throwaway environments, update `/etc/mydb/mydb.env` first if you do not want the default credentials.

Manage the service:

```bash
sudo systemctl restart mydb
systemctl status mydb
```

Connect locally:

```bash
mydb shell --addr 127.0.0.1:4400 --username admin --password admin
```

## Build Once

From the workspace root:

```bash
cargo build --release -p db-node
```

Development binary output:

- Linux: `target/release/db-node`
- Windows: `target\release\db-node.exe`

## Direct Deployment on Linux

### Required

- The release binary.
- A writable deployment directory.
- A writable data directory.

### Example Layout

```text
/opt/db-node/
  db-node
  data/
```

### Start Manually

```bash
export DB_BIND_ADDR=127.0.0.1:4400
export DB_SERVER_NAME=db-node
export DB_USERNAME=app
export DB_PASSWORD=change-me
export DB_DATA_DIR=/opt/db-node/data
./db-node serve
```

### Background Process Example

```bash
nohup ./db-node serve > /var/log/db-node.log 2>&1 &
```

`systemd` is optional. No service file is shipped in this repository.

### Connect Locally

```bash
./db-node shell --addr 127.0.0.1:4400 --username app --password change-me
```

### TLS Test Deployment

For cross-host testing, configure TLS on the server:

```bash
export DB_BIND_ADDR=0.0.0.0:4400
export DB_TLS_MODE=require
export DB_TLS_CERT_PATH=/opt/db-node/certs/server.pem
export DB_TLS_KEY_PATH=/opt/db-node/certs/server-key.pem
export DB_USERNAME=app
export DB_PASSWORD=change-me
./db-node serve
```

Connect with a CA certificate:

```bash
./db-node shell --addr HOST:4400 --username app --password change-me \
  --tls-mode require --tls-ca-cert-path /opt/db-node/certs/ca.pem --tls-server-name db-node
```

## Direct Deployment on Windows

### Required

- `db-node.exe`
- A writable deployment directory.
- A writable data directory.

### Example Layout

```text
C:\services\db-node\
  db-node.exe
  data\
```

### Start in PowerShell

```powershell
$env:DB_BIND_ADDR = "127.0.0.1:4400"
$env:DB_SERVER_NAME = "db-node"
$env:DB_USERNAME = "app"
$env:DB_PASSWORD = "change-me"
$env:DB_DATA_DIR = "C:\services\db-node\data"
.\db-node.exe serve
```

### Start as a Background Job

```powershell
Start-Job -ScriptBlock {
  $env:DB_BIND_ADDR = "127.0.0.1:4400"
  $env:DB_SERVER_NAME = "db-node"
  $env:DB_USERNAME = "app"
  $env:DB_PASSWORD = "change-me"
  $env:DB_DATA_DIR = "C:\services\db-node\data"
  & "C:\services\db-node\db-node.exe" serve
}
```

Task Scheduler or NSSM are optional external ways to keep the process running, but they are not part of this workspace.

### Connect Locally

```powershell
.\db-node.exe shell --addr 127.0.0.1:4400 --username app --password change-me
```

## Docker Deployment Option

The repository includes a `Dockerfile` and `docker-compose.example.yml`.

Important limitation:

- Plaintext Docker port publishing is not accepted for public binds.
- For remote Docker access, run with TLS enabled and provide certificate/key paths inside the container.
- The provided compose example uses Linux `host` networking for the localhost development case.

### Build the Image

```bash
docker build -t db-node:local .
```

### Run on a Linux Host

```bash
docker compose -f docker-compose.example.yml up --build -d
```

Then connect from the same host:

```bash
cargo run -p db-node -- shell --addr 127.0.0.1:4400
```

## Operational Notes

- `Ctrl+C` triggers graceful shutdown in the server process.
- The startup log prints server name, bind address, and TLS status.
- If `DB_METRICS_ADDR` is set, the process also exposes localhost-only `GET /health` and `GET /metrics` endpoints.
- The shell can run interactively or with `--execute` for one-shot commands and multi-statement scripts.
- Back up the full `DB_DATA_DIR`, including `catalog.meta`, `operations.log`, `tables/`, and `indexes/`.
- Index durability defaults to checksummed snapshots in `DB_DATA_DIR/indexes`. Normal writes use dirty markers; full snapshots are written on checkpoint, backup, maintenance, and recovery paths. Set `DB_INDEX_DURABILITY=memory` only for development cases where startup index rebuilds are acceptable.
- `SHOW STORAGE STATUS` exposes index recovery mode, loaded/persisted snapshots, dirty-marker rebuilds, pending dirty indexes, fallback rebuilds, and recovery errors after startup.
- `SHOW REPLICATION STATUS` exposes role, term, leader id, quorum health, commit index, applied index, and log entries, but automated failover remains experimental.

## Not Yet Suitable For

- Internet-facing deployment
- Production cross-host client access
- Production-grade TLS/certificate operations
- Production multi-node HA/failover through the main server binary
