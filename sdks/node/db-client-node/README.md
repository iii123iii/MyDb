# db-client-node

Typed Node.js client for the custom database TCP protocol.

## Install

Requirements:

- Node.js 18+

From this package directory:

```bash
npm install
npm run build
```

The package entry point is `db-client-node` and the published files come from `dist/`.

## Example

```ts
import { Client } from "db-client-node";

const client = await Client.connect("127.0.0.1:4400", {
  username: "admin",
  password: "admin",
});

const result = await client.executeSql("SELECT * FROM users;");
for (const row of result.rows) {
  console.log(row.values);
}

const results = await client.executeSqlBatch(`
CREATE TABLE events (id INT PRIMARY KEY, name TEXT NOT NULL);
INSERT INTO events VALUES (1, 'start'), (2, 'stop');
INSERT INTO events VALUES (2, 'restart') ON CONFLICT DO NOTHING;
SELECT name, COUNT(*) FROM events GROUP BY name HAVING COUNT(*) >= 1 ORDER BY name;
UPDATE events SET name = lower(name) WHERE id = 1 RETURNING id, name;
SELECT * FROM events ORDER BY id;
DROP TABLE IF EXISTS old_events;
`);
console.log(results.at(-1)?.rows);

const statementId = await client.prepare("SELECT name FROM events WHERE id = $1;");
const prepared = await client.executePrepared(statementId, [1]);
console.log(prepared.first()?.values);
await client.closePrepared(statementId);

await client.close();
```

Prepared parameters are sent as typed values and are bound by the server before planning; the client does not interpolate values into SQL strings.

## API Notes

- `Client.connect(addr, options)` expects `addr` in `host:port` form.
- `executeSql(sql)` returns a single `ResultSet`.
- `executeSqlBatch(sql)` returns one `ResultSet` per statement in the batch.
- `prepare`, `executePrepared`, and `closePrepared` provide typed prepared-statement support.
- `ping(payload)` sends a wire-level ping and returns the server payload.

## TLS

```ts
const client = await Client.connect("127.0.0.1:4400", {
  username: "admin",
  password: "admin",
  tls: {
    caCertPath: "./certs/ca.pem",
    serverName: "db-node",
  },
});
```

`tls.caCertPath` is required when TLS is enabled. `tls.serverName` is optional and defaults to the requested host.
