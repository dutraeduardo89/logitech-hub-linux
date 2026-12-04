//! Shared daemon state guarded by an async read-write lock with broadcast push events.

use std::path::PathBuf;

use pineapple_core::config::AppConfig;
use pineapple_core::models::DeviceStatus;
use tokio::sync::broadcast;

/// Central runtime state owned by `logihub-daemon`.
#[derive(Debug)]
pub struct DaemonState {
    /// Loaded user configuration and profiles.
    pub config: AppConfig,
    /// Filesystem path used to persist configuration updates.
    pub config_path: PathBuf,
    /// Live snapshot of connected devices and active profile.
    pub status: DeviceStatus,
    /// Broadcast channel pushing `DeviceStatus` snapshots to subscribed IPC clients.
    pub events_tx: broadcast::Sender<DeviceStatus>,
}

impl DaemonState {
    /// Creates initial daemon state from loaded `config` and its `config_path`.
    pub fn new(config: AppConfig, config_path: PathBuf) -> Self {
        let status = DeviceStatus {
            active_profile: config.active_profile.clone(),
            notifications: config.notifications.clone(),
            ..DeviceStatus::default()
        };
        let (events_tx, _) = broadcast::channel(32);
        Self {
            config,
            config_path,
            status,
            events_tx,
        }
    }

    /// Broadcasts the current `status` snapshot to all subscribed IPC clients.
    pub fn publish_status(&self) {
        let _ = self.events_tx.send(self.status.clone());
    }
}
