use std::sync::Arc;

use db_auth::Authenticator;
use db_common::Result;
use db_config::{NodeConfig, TlsConfig};
use db_coordinator::DatabaseCoordinator;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::session::handle_client;
use crate::tls::tls_acceptor_for;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: String,
    pub server_name: String,
    pub tls: TlsConfig,
}

impl From<NodeConfig> for ServerConfig {
    fn from(value: NodeConfig) -> Self {
        Self { bind_addr: value.bind_addr, server_name: value.server_name, tls: value.tls }
    }
}

pub struct DatabaseServer {
    config: Arc<ServerConfig>,
    auth: Arc<Authenticator>,
    coordinator: Arc<DatabaseCoordinator>,
}

impl DatabaseServer {
    pub fn new(
        config: ServerConfig,
        auth: Authenticator,
        coordinator: DatabaseCoordinator,
    ) -> Self {
        Self { config: Arc::new(config), auth: Arc::new(auth), coordinator: Arc::new(coordinator) }
    }

    pub async fn serve(self) -> Result<()> {
        let (_shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        self.serve_until(shutdown_rx).await
    }

    pub async fn serve_until(self, mut shutdown: oneshot::Receiver<()>) -> Result<()> {
        let tls_acceptor = tls_acceptor_for(&self.config.tls)?;
        let listener = TcpListener::bind(&self.config.bind_addr).await?;
        loop {
            tokio::select! {
                accept_result = listener.accept() => {
                    let (stream, _) = accept_result?;
                    let config = Arc::clone(&self.config);
                    let auth = Arc::clone(&self.auth);
                    let coordinator = Arc::clone(&self.coordinator);
                    let tls_acceptor = tls_acceptor.clone();
                    tokio::spawn(async move {
                        if let Err(error) = handle_client(stream, tls_acceptor, config, auth, coordinator).await
                            && (!matches!(error.kind, db_common::ErrorKind::Io)
                                || !error.message.contains("early eof"))
                        {
                            eprintln!("connection error: {error}");
                        }
                    });
                }
                _ = &mut shutdown => break,
            }
        }
        Ok(())
    }
}
