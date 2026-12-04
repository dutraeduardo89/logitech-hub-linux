//! Background hardware service for Pineapple Hub.

mod ipc;
mod state;

use std::sync::Arc;

use pineapple_core::config::{AppConfig, default_config_path};
use pineapple_core::ipc::default_socket_path;
use tokio::sync::{RwLock, watch};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::ipc::run_ipc_server;
use crate::state::DaemonState;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = default_config_path();
    let (config, warning) = AppConfig::load_from_path(&config_path);
    if let Some(msg) = warning {
        warn!("{msg}");
    }

    let socket_path = default_socket_path();
    info!(
        active_profile = %config.active_profile,
        socket = %socket_path.display(),
        "starting pineapple-daemon"
    );

    let state = Arc::new(RwLock::new(DaemonState::new(config, config_path)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let ipc_task = tokio::spawn(run_ipc_server(socket_path, state, shutdown_rx));

    wait_for_shutdown_signal().await;
    info!("shutdown signal received");
    let _ = shutdown_tx.send(true);

    match ipc_task.await {
        Ok(Ok(())) => info!("pineapple-daemon stopped cleanly"),
        Ok(Err(err)) => error!(error = %err, "IPC server exited with error"),
        Err(err) => error!(error = %err, "IPC task panicked"),
    }
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = match signal(SignalKind::terminate()) {
            Ok(s) => Some(s),
            Err(err) => {
                warn!(error = %err, "failed to install SIGTERM handler");
                None
            }
        };

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
