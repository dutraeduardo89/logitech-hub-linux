//! Background hardware service for Pineapple Hub.

use pineapple_core::config::{AppConfig, default_config_path};
use pineapple_core::ipc::default_socket_path;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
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
        "pineapple-daemon workspace stub initialized"
    );
}
