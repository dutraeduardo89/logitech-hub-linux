//! Shared daemon state guarded by an async read-write lock.

use std::path::PathBuf;

use pineapple_core::config::AppConfig;
use pineapple_core::models::DeviceStatus;

/// Central runtime state owned by `pineapple-daemon`.
#[derive(Debug)]
pub struct DaemonState {
    /// Loaded user configuration and profiles.
    pub config: AppConfig,
    /// Filesystem path used to persist configuration updates.
    pub config_path: PathBuf,
    /// Live snapshot of connected devices and active profile.
    pub status: DeviceStatus,
}

impl DaemonState {
    /// Creates initial daemon state from loaded `config` and its `config_path`.
    pub fn new(config: AppConfig, config_path: PathBuf) -> Self {
        let status = DeviceStatus {
            active_profile: config.active_profile.clone(),
            notifications: config.notifications.clone(),
            ..DeviceStatus::default()
        };
        Self {
            config,
            config_path,
            status,
        }
    }
}
