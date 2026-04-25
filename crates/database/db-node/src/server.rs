use std::path::Path;
use std::time::Duration;

use db_auth::Authenticator;
use db_config::{
    IndexDurabilityMode, MaintenanceConfig, NodeConfig, StorageConfig, WalOversizePolicy,
};
use db_coordinator::DatabaseCoordinator;
use db_network::{DatabaseServer, ServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub(crate) async fn run_server() -> Result<(), Box<dyn std::error::Error>> {
    let config = NodeConfig::from_env();
    config.validate()?;
    let cluster_nodes = config.cluster_nodes()?;
    db_observability::init(&config.server_name, &config.bind_addr);
    eprintln!("tls: {}", config.tls_status());

    let auth = if let Some(password_hash) = &config.password_hash {
        Authenticator::with_password_hash(config.username.clone(), password_hash)?
    } else {
        Authenticator::new(config.username.clone(), config.password.clone())
    };
    let recovery_started = std::time::Instant::now();
    let index_dir = config.storage.index_dir.as_ref().map(Path::new).map(Path::to_path_buf);
    let index_snapshots_enabled = config.storage.index_durability == IndexDurabilityMode::Snapshot;
    let coordinator = DatabaseCoordinator::with_storage_and_topology_and_index_dir(
        Path::new(&config.data_dir),
        config.node_id,
        cluster_nodes,
        config.username.clone(),
        config.password.clone(),
        index_dir,
        index_snapshots_enabled,
    )?;
    db_observability::recovery_observed(recovery_started.elapsed().as_millis() as u64);
    let maintenance = config.maintenance.clone();
    let storage = config.storage.clone();
    let metrics_addr = config.metrics_addr.clone();
    let maintenance_coordinator = coordinator.clone();
    let server = DatabaseServer::new(ServerConfig::from(config), auth, coordinator);

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let maintenance_task = if maintenance.enabled {
        Some(tokio::spawn(run_maintenance_loop(maintenance_coordinator, maintenance, storage)))
    } else {
        None
    };
    let metrics_task = metrics_addr.map(|addr| tokio::spawn(run_metrics_server(addr)));
    let mut server_task = tokio::spawn(server.serve_until(shutdown_rx));

    tokio::select! {
        result = &mut server_task => {
            result??;
        }
        signal = tokio::signal::ctrl_c() => {
            signal?;
            eprintln!("shutdown signal received");
            let _ = shutdown_tx.send(());
            server_task.await??;
        }
    }

    if let Some(task) = maintenance_task {
        task.abort();
        let _ = task.await;
    }
    if let Some(task) = metrics_task {
        task.abort();
        let _ = task.await;
    }

    Ok(())
}

async fn run_maintenance_loop(
    coordinator: DatabaseCoordinator,
    config: MaintenanceConfig,
    storage: StorageConfig,
) {
    let interval_secs = config
        .checkpoint_interval_secs
        .min(config.vacuum_interval_secs)
        .min(storage.index_checkpoint_interval_secs)
        .max(1);
    let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
    loop {
        interval.tick().await;
        let coordinator = coordinator.clone();
        let config = config.clone();
        match tokio::task::spawn_blocking(move || {
            let wal_bytes = coordinator.wal_bytes().unwrap_or(0);
            let oversized = wal_bytes > config.checkpoint_max_wal_bytes;
            db_observability::storage_observed(wal_bytes, oversized);
            if oversized {
                eprintln!(
                    "event=wal_oversize wal_bytes={} max_wal_bytes={} policy={:?}",
                    wal_bytes, config.checkpoint_max_wal_bytes, config.wal_oversize_policy
                );
            }
            let max_wal_bytes = match config.wal_oversize_policy {
                WalOversizePolicy::Force => u64::MAX,
                WalOversizePolicy::Skip | WalOversizePolicy::Warn => {
                    config.checkpoint_max_wal_bytes
                }
            };
            let checkpoint_started = std::time::Instant::now();
            let checkpoint =
                coordinator.run_checkpoint_once(config.checkpoint_wal_bytes, max_wal_bytes)?;
            db_observability::checkpoint_observed(checkpoint_started.elapsed().as_millis() as u64);
            let vacuum_started = std::time::Instant::now();
            let mut stats = coordinator.run_vacuum_once(config.vacuum_min_dead_rows)?;
            db_observability::vacuum_observed(vacuum_started.elapsed().as_millis() as u64);
            stats.checkpoint = checkpoint;
            Ok::<_, db_common::DbError>(stats)
        })
        .await
        {
            Ok(Ok(stats)) => {
                db_observability::maintenance_finished(
                    stats.checkpoint.before_bytes != stats.checkpoint.after_bytes,
                    stats.vacuum.scanned_versions > 0,
                );
            }
            Ok(Err(error)) => eprintln!("maintenance error: {error}"),
            Err(error) => eprintln!("maintenance task join error: {error}"),
        }
    }
}

async fn run_metrics_server(addr: String) {
    let listener = match TcpListener::bind(&addr).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("metrics bind error: {error}");
            return;
        }
    };
    eprintln!("event=metrics_start bind_addr={addr}");
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        tokio::spawn(async move {
            let mut buffer = [0_u8; 1024];
            let bytes = match stream.read(&mut buffer).await {
                Ok(bytes) => bytes,
                Err(_) => return,
            };
            let request = String::from_utf8_lossy(&buffer[..bytes]);
            let (status, body) = if request.starts_with("GET /health ") {
                ("200 OK", db_observability::health_body().to_string())
            } else if request.starts_with("GET /metrics ") {
                ("200 OK", db_observability::metrics_body())
            } else {
                ("404 Not Found", "not found\n".to_string())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        });
    }
}
