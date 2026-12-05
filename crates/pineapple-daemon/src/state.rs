//! Shared daemon state guarded by an async read-write lock with broadcast push events.

use std::path::PathBuf;

use pineapple_core::config::AppConfig;
use pineapple_core::models::DeviceStatus;
use tokio::sync::{broadcast, mpsc};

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
    /// Optional wakeup sender to trigger an immediate G733 fast-verify probe (e.g. on HID++ `0x05`).
    pub g733_wake_tx: Option<mpsc::Sender<()>>,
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
            g733_wake_tx: None,
        }
    }

    /// Wakes the G733 poll loop immediately for fast-verify probing.
    pub fn wake_g733_probe(&self) {
        if let Some(tx) = &self.g733_wake_tx {
            let _ = tx.try_send(());
        }
    }

    /// Broadcasts the current `status` snapshot to all subscribed IPC clients.
    pub fn publish_status(&self) {
        let _ = self.events_tx.send(self.status.clone());
    }
}
