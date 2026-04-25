# db-client-python

Typed Python client for the custom database TCP protocol.

## Install

Requirements:

- Python 3.10+

From this package directory:

```bash
python -m pip install -e .
```

The import package is `db_client`, while the distribution name is `db-client-python`.

## Example

```python
from db_client import Client, TlsConfig

client = Client.connect("127.0.0.1:4400", username="admin", password="admin")
result = client.execute_sql("SELECT * FROM users;")
for row in result.rows:
    print(row.values)

results = client.execute_sql_batch("""
CREATE TABLE events (id INT PRIMARY KEY, name TEXT NOT NULL);
INSERT INTO events VALUES (1, 'start'), (2, 'stop');
INSERT INTO events VALUES (2, 'restart') ON CONFLICT DO NOTHING;
SELECT name, COUNT(*) FROM events GROUP BY name HAVING COUNT(*) >= 1 ORDER BY name;
UPDATE events SET name = lower(name) WHERE id = 1 RETURNING id, name;
SELECT * FROM events ORDER BY id;
DROP TABLE IF EXISTS old_events;
""")
print(results[-1].rows)

statement_id = client.prepare("SELECT name FROM events WHERE id = $1;")
prepared = client.execute_prepared(statement_id, [1])
print(prepared.first().values if prepared.first() else None)
client.close_prepared(statement_id)

client.close()
```

Prepared parameters are sent as typed values and are bound by the server before planning; the client does not interpolate values into SQL strings.

## API Notes

- `Client.connect(addr, username=..., password=...)` expects `addr` in `host:port` form.
- `execute_sql(sql)` returns a single `ResultSet`.
- `execute_sql_batch(sql)` returns one `ResultSet` per statement in the batch.
- `prepare`, `execute_prepared`, and `close_prepared` provide typed prepared-statement support.
- `ping(payload)` sends a wire-level ping and returns the server payload.

## TLS

```python
client = Client.connect(
    "127.0.0.1:4400",
    username="admin",
    password="admin",
    tls=TlsConfig(ca_cert_path="./certs/ca.pem", server_name="db-node"),
)
```

`TlsConfig.ca_cert_path` is required when TLS is enabled. `server_name` is optional and defaults to the requested host.
