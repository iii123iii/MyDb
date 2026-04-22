use std::path::Path;
use std::time::Duration;

use db_auth::Authenticator;
use db_config::{MaintenanceConfig, NodeConfig};
use db_coordinator::DatabaseCoordinator;
use db_network::{DatabaseServer, ServerConfig};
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
    let coordinator = DatabaseCoordinator::with_storage_and_topology(
        Path::new(&config.data_dir),
        config.node_id,
        cluster_nodes,
        config.username.clone(),
        config.password.clone(),
    )?;
    coordinator.rebuild_all_indexes()?;
    let maintenance = config.maintenance.clone();
    let maintenance_coordinator = coordinator.clone();
    let server = DatabaseServer::new(ServerConfig::from(config), auth, coordinator);

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let maintenance_task = if maintenance.enabled {
        Some(tokio::spawn(run_maintenance_loop(maintenance_coordinator, maintenance)))
    } else {
        None
    };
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

    Ok(())
}

async fn run_maintenance_loop(coordinator: DatabaseCoordinator, config: MaintenanceConfig) {
    let interval_secs = config.checkpoint_interval_secs.min(config.vacuum_interval_secs).max(1);
    let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
    loop {
        interval.tick().await;
        let coordinator = coordinator.clone();
        let config = config.clone();
        match tokio::task::spawn_blocking(move || {
            coordinator.run_maintenance_once(
                config.checkpoint_wal_bytes,
                config.checkpoint_max_wal_bytes,
                config.vacuum_min_dead_rows,
            )
        })
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => eprintln!("maintenance error: {error}"),
            Err(error) => eprintln!("maintenance task join error: {error}"),
        }
    }
}
