#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::{IpAddr, Ipv4Addr};

    use db_auth::Authenticator;
    use db_client_rust::{Client, ClientTlsConfig};
    use db_common::{DbError, next_identifier};
    use db_config::{TlsClientAuthMode, TlsConfig, TlsMode};
    use db_coordinator::DatabaseCoordinator;
    use db_network::{DatabaseServer, ServerConfig};
    use db_sharding::ShardMap;
    use db_types::Value;
    use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SanType};
    use tokio::sync::oneshot;
    use tokio::time::{Duration, sleep};

    async fn connect_with_retry(bind_addr: &str) -> Result<Client, DbError> {
        for attempt in 0..20 {
            match Client::connect(bind_addr, "admin", "admin").await {
                Ok(client) => return Ok(client),
                Err(_error) if attempt < 19 => sleep(Duration::from_millis(25)).await,
                Err(error) => return Err(error),
            }
        }
        unreachable!("retry loop must return")
    }

    #[tokio::test]
    async fn client_can_create_insert_select_and_delete() {
        let bind_addr = "127.0.0.1:4410".to_string();
        let data_dir = temp_test_dir("db-basic");
        let server = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&data_dir).expect("coordinator with storage"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(server.serve_until(shutdown_rx));
        let mut client = connect_with_retry(&bind_addr).await.expect("connect client");
        let pong = client.ping("hello").await.expect("ping");
        assert_eq!(pong, "hello");

        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create table");
        client.execute_sql("INSERT INTO users VALUES (1, 'alice');").await.expect("insert row");
        client.execute_sql("INSERT INTO users VALUES (2, 'bob');").await.expect("insert row two");
        let result = client.execute_sql("SELECT * FROM users;").await.expect("select rows");
        assert_eq!(result.columns.len(), 2);
        assert_eq!(result.rows.len(), 2);

        let filtered = client
            .execute_sql("SELECT * FROM users WHERE id = 2 AND name = 'bob';")
            .await
            .expect("select filtered rows");
        assert_eq!(filtered.rows.len(), 1);

        let deleted =
            client.execute_sql("DELETE FROM users WHERE id = 1;").await.expect("delete rows");
        assert_eq!(deleted.affected_rows, 1);

        let remaining = client.execute_sql("SELECT * FROM users;").await.expect("select remaining");
        assert_eq!(remaining.rows.len(), 1);

        let _ = shutdown_tx.send(());
        server_task.await.expect("server join").expect("server result");
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn state_survives_restart_via_operation_log_and_page_files() {
        let bind_addr = "127.0.0.1:4411".to_string();
        let log_dir = std::env::temp_dir().join(format!("db-restart-{:x?}", next_identifier()));
        let _ = fs::remove_dir_all(&log_dir);
        fs::create_dir_all(&log_dir).expect("create log dir");
        let table_path = log_dir.join("tables").join("users.pages");

        let first = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&log_dir).expect("coordinator with storage"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let first_task = tokio::spawn(first.serve_until(shutdown_rx));
        let mut client = connect_with_retry(&bind_addr).await.expect("connect first");
        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create table");
        client.execute_sql("INSERT INTO users VALUES (7, 'persisted');").await.expect("insert row");
        client
            .execute_sql("INSERT INTO users VALUES (8, 'second');")
            .await
            .expect("insert row two");
        for _ in 0..20 {
            if table_path.exists() {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        assert!(table_path.exists());

        drop(client);
        let _ = shutdown_tx.send(());
        first_task.await.expect("first join").expect("first server");

        let second = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&log_dir).expect("recover coordinator"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let second_task = tokio::spawn(second.serve_until(shutdown_rx));
        let mut client = connect_with_retry(&bind_addr).await.expect("connect second");
        let result = client
            .execute_sql("SELECT * FROM users WHERE id >= 7;")
            .await
            .expect("select recovered");
        assert_eq!(result.rows.len(), 2);

        let deleted = client
            .execute_sql("DELETE FROM users WHERE id = 7;")
            .await
            .expect("delete recovered row");
        assert_eq!(deleted.affected_rows, 1);

        let remaining = client.execute_sql("SELECT * FROM users;").await.expect("select remaining");
        assert_eq!(remaining.rows.len(), 1);

        let _ = shutdown_tx.send(());
        second_task.await.expect("second join").expect("second server");
        let _ = fs::remove_dir_all(&log_dir);
    }

    #[tokio::test]
    async fn client_and_server_can_exchange_queries_over_tls() {
        let bind_addr = "127.0.0.1:4412".to_string();
        let tls_dir = std::env::temp_dir().join(format!("db-tls-{:x?}", next_identifier()));
        let data_dir = temp_test_dir("db-tls-data");
        fs::create_dir_all(&tls_dir).expect("create tls temp dir");
        let cert_path = tls_dir.join("server.pem");
        let key_path = tls_dir.join("server.key");
        write_test_certificate(&cert_path, &key_path);

        let server = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: TlsConfig {
                    mode: TlsMode::Require,
                    cert_path: Some(cert_path.display().to_string()),
                    key_path: Some(key_path.display().to_string()),
                    ca_cert_path: None,
                    client_auth: TlsClientAuthMode::Disabled,
                    cert_reload_interval_secs: 300,
                },
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&data_dir).expect("coordinator with storage"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(server.serve_until(shutdown_rx));

        let tls = ClientTlsConfig {
            ca_cert_path: cert_path.display().to_string(),
            server_name: Some("localhost".to_string()),
        };
        let mut client =
            connect_tls_with_retry(&bind_addr, &tls).await.expect("connect tls client");
        let pong = client.ping("secure").await.expect("tls ping");
        assert_eq!(pong, "secure");

        client
            .execute_sql("CREATE TABLE secure_users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create secure table");
        client
            .execute_sql("INSERT INTO secure_users VALUES (1, 'alice');")
            .await
            .expect("insert secure row");
        let result =
            client.execute_sql("SELECT * FROM secure_users;").await.expect("select secure rows");
        assert_eq!(result.rows.len(), 1);

        let _ = shutdown_tx.send(());
        server_task.await.expect("tls server join").expect("tls server result");
        let _ = fs::remove_dir_all(&tls_dir);
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn client_can_use_order_by_offset_aggregates_and_join() {
        let bind_addr = "127.0.0.1:4413".to_string();
        let data_dir = temp_test_dir("db-advanced");
        let server = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&data_dir).expect("coordinator with storage"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(server.serve_until(shutdown_rx));
        let mut client = connect_with_retry(&bind_addr).await.expect("connect client");

        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create users");
        client
            .execute_sql(
                "CREATE TABLE posts (id INT NOT NULL, user_id INT NOT NULL, title TEXT NOT NULL);",
            )
            .await
            .expect("create posts");

        for sql in [
            "INSERT INTO users VALUES (2, 'bob');",
            "INSERT INTO users VALUES (1, 'alice');",
            "INSERT INTO users VALUES (3, 'carol');",
            "INSERT INTO posts VALUES (10, 1, 'hello');",
            "INSERT INTO posts VALUES (11, 1, 'world');",
            "INSERT INTO posts VALUES (12, 2, 'rust');",
        ] {
            client.execute_sql(sql).await.expect("seed row");
        }

        let ordered = client
            .execute_sql("SELECT id FROM users ORDER BY name OFFSET 1 LIMIT 1;")
            .await
            .expect("ordered select");
        assert_eq!(ordered.rows[0].values[0], Value::Integer(2));

        let aggregate = client
            .execute_sql("SELECT COUNT(*), SUM(id), AVG(id) FROM users;")
            .await
            .expect("aggregate select");
        assert_eq!(
            aggregate.rows[0].values,
            vec![Value::BigInt(3), Value::BigInt(6), Value::BigInt(2)]
        );

        let joined = client
            .execute_sql(
                "SELECT u.name, p.title FROM users AS u INNER JOIN posts AS p ON u.id = p.user_id ORDER BY p.title;",
            )
            .await
            .expect("join select");
        assert_eq!(joined.rows.len(), 3);

        let _ = shutdown_tx.send(());
        server_task.await.expect("server join").expect("server result");
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn client_reads_multi_chunk_empty_and_batch_results() {
        let bind_addr = "127.0.0.1:4420".to_string();
        let data_dir = temp_test_dir("db-multi-chunk");
        let server = DatabaseServer::new(
            ServerConfig {
                bind_addr: bind_addr.clone(),
                server_name: "db-test-node".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage(&data_dir).expect("coordinator with storage"),
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(server.serve_until(shutdown_rx));
        let mut client = connect_with_retry(&bind_addr).await.expect("connect client");

        client
            .execute_sql("CREATE TABLE blobs (id INT NOT NULL, payload TEXT NOT NULL);")
            .await
            .expect("create blobs");
        let payload = "x".repeat(3_000);
        for id in 0..300 {
            client
                .execute_sql(format!("INSERT INTO blobs VALUES ({id}, '{payload}');"))
                .await
                .expect("insert blob");
        }

        let empty =
            client.execute_sql("SELECT * FROM blobs WHERE id < 0;").await.expect("empty select");
        assert_eq!(empty.rows.len(), 0);

        let large = client
            .execute_sql("SELECT payload FROM blobs ORDER BY id;")
            .await
            .expect("large select");
        assert_eq!(large.rows.len(), 300);

        let batch = client
            .execute_sql_batch("SELECT payload FROM blobs ORDER BY id; SELECT COUNT(*) FROM blobs;")
            .await
            .expect("batch select");
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].rows.len(), 300);
        assert_eq!(batch[1].rows[0].values[0], Value::BigInt(300));

        let _ = shutdown_tx.send(());
        server_task.await.expect("server join").expect("server result");
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn node_can_forward_shard_targeted_work_to_another_node() {
        let node1_addr = "127.0.0.1:4414".to_string();
        let node2_addr = "127.0.0.1:4415".to_string();
        let node1_dir = temp_test_dir("db-cluster-node1");
        let node2_dir = temp_test_dir("db-cluster-node2");
        let cluster_nodes = [(1_u64, node1_addr.clone()), (2_u64, node2_addr.clone())]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();

        let node2 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node2_addr.clone(),
                server_name: "db-node-2".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage_and_topology(
                &node2_dir,
                2,
                cluster_nodes.clone(),
                "admin".to_string(),
                "admin".to_string(),
            )
            .expect("coordinator node 2"),
        );
        let (node2_shutdown_tx, node2_shutdown_rx) = oneshot::channel();
        let node2_task = tokio::spawn(node2.serve_until(node2_shutdown_rx));

        let node1 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node1_addr.clone(),
                server_name: "db-node-1".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage_and_topology(
                &node1_dir,
                1,
                cluster_nodes.clone(),
                "admin".to_string(),
                "admin".to_string(),
            )
            .expect("coordinator node 1"),
        );
        let (node1_shutdown_tx, node1_shutdown_rx) = oneshot::channel();
        let node1_task = tokio::spawn(node1.serve_until(node1_shutdown_rx));

        let mut client = connect_with_retry(&node1_addr).await.expect("connect node1 client");
        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create table clusterwide");

        let shard_map = ShardMap::new(8, vec![1, 2]);
        let routed_id = (1..=256)
            .find(|id| shard_map.assign(&format!("users:{id}")).node_id == 2)
            .expect("find key that routes to node 2");

        client
            .execute_sql(&format!("INSERT INTO users VALUES ({routed_id}, 'remote');"))
            .await
            .expect("insert remotely routed row");

        let result = client
            .execute_sql(&format!("SELECT * FROM users WHERE id = {routed_id};"))
            .await
            .expect("select remotely routed row");
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0].values[1], Value::Text("remote".to_string()));

        let node2_pages = fs::read_dir(node2_dir.join("tables"))
            .expect("read node2 tables")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".pages"))
            .count();
        assert!(node2_pages >= 1);

        drop(client);
        let _ = node1_shutdown_tx.send(());
        let _ = node2_shutdown_tx.send(());
        node1_task.await.expect("node1 join").expect("node1 result");
        node2_task.await.expect("node2 join").expect("node2 result");
        let _ = fs::remove_dir_all(&node1_dir);
        let _ = fs::remove_dir_all(&node2_dir);
    }

    #[tokio::test]
    async fn node_can_fan_out_reads_and_clusterwide_deletes() {
        let node1_addr = "127.0.0.1:4416".to_string();
        let node2_addr = "127.0.0.1:4417".to_string();
        let node1_dir = temp_test_dir("db-cluster-read-node1");
        let node2_dir = temp_test_dir("db-cluster-read-node2");
        let cluster_nodes = [(1_u64, node1_addr.clone()), (2_u64, node2_addr.clone())]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();

        let node2 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node2_addr.clone(),
                server_name: "db-node-2".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage_and_topology(
                &node2_dir,
                2,
                cluster_nodes.clone(),
                "admin".to_string(),
                "admin".to_string(),
            )
            .expect("coordinator node 2"),
        );
        let (node2_shutdown_tx, node2_shutdown_rx) = oneshot::channel();
        let node2_task = tokio::spawn(node2.serve_until(node2_shutdown_rx));

        let node1 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node1_addr.clone(),
                server_name: "db-node-1".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage_and_topology(
                &node1_dir,
                1,
                cluster_nodes.clone(),
                "admin".to_string(),
                "admin".to_string(),
            )
            .expect("coordinator node 1"),
        );
        let (node1_shutdown_tx, node1_shutdown_rx) = oneshot::channel();
        let node1_task = tokio::spawn(node1.serve_until(node1_shutdown_rx));

        let mut client = connect_with_retry(&node1_addr).await.expect("connect node1 client");
        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create users");

        let shard_map = ShardMap::new(8, vec![1, 2]);
        let node1_id = (1..=256)
            .find(|id| shard_map.assign(&format!("users:{id}")).node_id == 1)
            .expect("id on node1");
        let node2_id = (1..=256)
            .find(|id| shard_map.assign(&format!("users:{id}")).node_id == 2)
            .expect("id on node2");

        client
            .execute_sql(&format!("INSERT INTO users VALUES ({node1_id}, 'left');"))
            .await
            .expect("insert node1");
        client
            .execute_sql(&format!("INSERT INTO users VALUES ({node2_id}, 'right');"))
            .await
            .expect("insert node2");

        let rows =
            client.execute_sql("SELECT * FROM users ORDER BY id;").await.expect("fanout read");
        assert_eq!(rows.rows.len(), 2);

        let aggregate = client
            .execute_sql("SELECT COUNT(*), SUM(id), MAX(id) FROM users;")
            .await
            .expect("aggregate fanout read");
        assert_eq!(aggregate.rows[0].values[0], Value::BigInt(2));

        let avg = client.execute_sql("SELECT AVG(id) FROM users;").await.expect("avg fanout read");
        assert_eq!(avg.rows[0].values[0], Value::BigInt((node1_id + node2_id) as i64 / 2));

        let deleted = client
            .execute_sql("DELETE FROM users WHERE name != 'nope';")
            .await
            .expect("clusterwide delete");
        assert_eq!(deleted.affected_rows, 2);

        let remaining =
            client.execute_sql("SELECT * FROM users;").await.expect("select after delete");
        assert_eq!(remaining.rows.len(), 0);

        drop(client);
        let _ = node1_shutdown_tx.send(());
        let _ = node2_shutdown_tx.send(());
        node1_task.await.expect("node1 join").expect("node1 result");
        node2_task.await.expect("node2 join").expect("node2 result");
        let _ = fs::remove_dir_all(&node1_dir);
        let _ = fs::remove_dir_all(&node2_dir);
    }

    #[tokio::test]
    async fn remote_replication_log_is_shipped_to_peer_node() {
        let node1_addr = "127.0.0.1:4418".to_string();
        let node2_addr = "127.0.0.1:4419".to_string();
        let node1_dir = temp_test_dir("db-cluster-repl-node1");
        let node2_dir = temp_test_dir("db-cluster-repl-node2");
        let cluster_nodes = [(1_u64, node1_addr.clone()), (2_u64, node2_addr.clone())]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();

        let coordinator2 = DatabaseCoordinator::with_storage_and_topology(
            &node2_dir,
            2,
            cluster_nodes.clone(),
            "admin".to_string(),
            "admin".to_string(),
        )
        .expect("coordinator node 2");
        let node2 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node2_addr.clone(),
                server_name: "db-node-2".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            coordinator2.clone(),
        );
        let (node2_shutdown_tx, node2_shutdown_rx) = oneshot::channel();
        let node2_task = tokio::spawn(node2.serve_until(node2_shutdown_rx));

        let node1 = DatabaseServer::new(
            ServerConfig {
                bind_addr: node1_addr.clone(),
                server_name: "db-node-1".to_string(),
                tls: disabled_tls_config(),
            },
            Authenticator::new("admin", "admin"),
            DatabaseCoordinator::with_storage_and_topology(
                &node1_dir,
                1,
                cluster_nodes.clone(),
                "admin".to_string(),
                "admin".to_string(),
            )
            .expect("coordinator node 1"),
        );
        let (node1_shutdown_tx, node1_shutdown_rx) = oneshot::channel();
        let node1_task = tokio::spawn(node1.serve_until(node1_shutdown_rx));

        let mut client = connect_with_retry(&node1_addr).await.expect("connect node1 client");
        client
            .execute_sql("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL);")
            .await
            .expect("create users");
        let shard_map = ShardMap::new(8, vec![1, 2]);
        let node1_id = (1..=256)
            .find(|id| shard_map.assign(&format!("users:{id}")).node_id == 1)
            .expect("id on node1");
        client
            .execute_sql(&format!("INSERT INTO users VALUES ({node1_id}, 'leader-write');"))
            .await
            .expect("insert node1 write");

        for _ in 0..20 {
            if coordinator2.replica_log_len("users", 1).expect("replica log len") > 0 {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        assert!(coordinator2.replica_log_len("users", 1).expect("replica log len") > 0);

        drop(client);
        let _ = node2_shutdown_tx.send(());
        node2_task.await.expect("node2 join").expect("node2 result");

        let restarted_coordinator2 = DatabaseCoordinator::with_storage_and_topology(
            &node2_dir,
            2,
            cluster_nodes.clone(),
            "admin".to_string(),
            "admin".to_string(),
        )
        .expect("restart coordinator node 2");
        assert!(restarted_coordinator2.replica_log_len("users", 1).expect("replica log len") > 0);

        let _ = node1_shutdown_tx.send(());
        node1_task.await.expect("node1 join").expect("node1 result");
        let _ = fs::remove_dir_all(&node1_dir);
        let _ = fs::remove_dir_all(&node2_dir);
    }

    fn disabled_tls_config() -> TlsConfig {
        TlsConfig {
            mode: TlsMode::Disabled,
            cert_path: None,
            key_path: None,
            ca_cert_path: None,
            client_auth: TlsClientAuthMode::Disabled,
            cert_reload_interval_secs: 300,
        }
    }

    fn temp_test_dir(prefix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{:x?}", next_identifier()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    async fn connect_tls_with_retry(
        bind_addr: &str,
        tls: &ClientTlsConfig,
    ) -> Result<Client, DbError> {
        for attempt in 0..20 {
            match Client::connect_tls(bind_addr, "admin", "admin", tls).await {
                Ok(client) => return Ok(client),
                Err(_error) if attempt < 19 => sleep(Duration::from_millis(25)).await,
                Err(error) => return Err(error),
            }
        }
        unreachable!("retry loop must return")
    }

    fn write_test_certificate(cert_path: &std::path::Path, key_path: &std::path::Path) {
        let key_pair = KeyPair::generate().expect("generate key pair");
        let mut params =
            CertificateParams::new(vec!["localhost".to_string()]).expect("cert params");
        params.distinguished_name = DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, "localhost");
        params.subject_alt_names.push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let cert = params.self_signed(&key_pair).expect("self signed cert");
        fs::write(cert_path, cert.pem()).expect("write cert pem");
        fs::write(key_path, key_pair.serialize_pem()).expect("write key pem");
    }
}
