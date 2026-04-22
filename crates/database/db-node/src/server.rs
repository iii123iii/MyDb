use std::path::Path;

use db_auth::Authenticator;
use db_config::NodeConfig;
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
    let server = DatabaseServer::new(ServerConfig::from(config), auth, coordinator);

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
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

    Ok(())
}
