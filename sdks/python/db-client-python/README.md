# db-client-python

Typed Python client for the custom database TCP protocol.

## Example

```python
from db_client import Client, TlsConfig

client = Client.connect("127.0.0.1:4400", username="admin", password="admin")
result = client.execute_sql("SELECT * FROM users;")
for row in result.rows:
    print(row.values)

results = client.execute_sql_batch("""
CREATE TABLE events (id INT NOT NULL, name TEXT NOT NULL);
INSERT INTO events VALUES (1, 'start'), (2, 'stop');
SELECT * FROM events ORDER BY id;
""")
print(results[-1].rows)
client.close()
```
