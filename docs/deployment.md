# Deployment

## Current Deployment Envelope

This build is deployable as a localhost-only service.

It is not ready for direct public exposure because:

- TLS transport is not implemented.
- The server rejects non-localhost bind addresses.

That means the safe deployment shape today is:

- Run `mydb serve` from the Debian package, or `db-node serve` from a direct development build.
- Bind to `127.0.0.1:4400` or another localhost port.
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

Edit `/etc/mydb/mydb.env` before enabling the service in any non-throwaway environment, especially `DB_USERNAME` and `DB_PASSWORD`.

Start the service:

```bash
sudo systemctl enable --now mydb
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

- Because `db-node` rejects non-localhost binds, normal Docker port publishing is not a good fit for this build.
- The provided compose example therefore uses Linux `host` networking so the process can still bind `127.0.0.1` on the host.
- This is mainly useful on Linux hosts.
- It is not a practical remote-serving option on Windows Docker hosts with the current implementation.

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
- The shell can run interactively or with `--execute` for one-shot commands and multi-statement scripts.
- Back up the full `DB_DATA_DIR`.

## Not Yet Suitable For

- Internet-facing deployment
- Cross-host client access
- TLS termination inside the application
- Multi-node clustering through the main server binary
