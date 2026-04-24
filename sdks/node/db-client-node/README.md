# db-client-node

Typed Node.js client for the custom database TCP protocol.

## Install

From this package directory:

```bash
npm install
npm run build
```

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
CREATE TABLE events (id INT NOT NULL, name TEXT NOT NULL);
INSERT INTO events VALUES (1, 'start'), (2, 'stop');
SELECT * FROM events ORDER BY id;
`);
console.log(results.at(-1)?.rows);

await client.close();
```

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
