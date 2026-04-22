# db-client-python

Typed Python client for the custom database TCP protocol.

## Example

```python
from db_client import Client, TlsConfig

client = Client.connect("127.0.0.1:4400", username="admin", password="admin")
result = client.execute_sql("SELECT * FROM users;")
for row in result.rows:
    print(row.values)
client.close()
```
