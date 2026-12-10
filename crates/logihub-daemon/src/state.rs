//! Shared daemon state guarded by an async read-write lock with broadcast push events.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use logihub_core::config::AppConfig;
use logihub_core::models::DeviceStatus;
use tokio::sync::{broadcast, mpsc};

use crate::hid_actor::HidActorHandle;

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
    /// Persistent `/dev/hidraw` actor handle shared across polling, IPC, and profile sync.
    pub hid_actor: Option<HidActorHandle>,
    /// Number of currently connected desktop GUI subscriber streams.
    pub active_gui_subscribers: Arc<AtomicUsize>,
    /// Flag indicating the system is suspended (`PrepareForSleep(true)` .. `(false)`).
    pub suspended: Arc<AtomicBool>,
    /// Monotonic counter bumped whenever the user manually switches profiles via IPC.
    pub manual_profile_epoch: Arc<AtomicU64>,
}

impl DaemonState {
    /// Creates initial daemon state from loaded `config` and its `config_path`.
    pub fn new(config: AppConfig, config_path: PathBuf) -> Self {
        let active_prof = config.profiles.get(&config.active_profile);
        let active_eq_preset = active_prof.and_then(|p| p.easyeffects_preset.clone());
        let sync_lightsync_devices = active_prof.is_some_and(|p| p.sync_lightsync_devices);
        let mut status = DeviceStatus {
            active_profile: config.active_profile.clone(),
            notifications: config.notifications.clone(),
            auto_profile: config.auto_profile.clone(),
            sync_lightsync_devices,
            ..DeviceStatus::default()
        };
        status.audio.active_eq_preset = active_eq_preset;
        let (events_tx, _) = broadcast::channel(32);
        Self {
            config,
            config_path,
            status,
            events_tx,
            g733_wake_tx: None,
            hid_actor: None,
            active_gui_subscribers: Arc::new(AtomicUsize::new(0)),
            suspended: Arc::new(AtomicBool::new(false)),
            manual_profile_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Bumps and returns the manual profile switch epoch so Auto-Profile respects manual overrides.
    pub fn mark_manual_profile_switch(&self) -> u64 {
        self.manual_profile_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Returns the current manual profile switch epoch.
    pub fn manual_profile_epoch(&self) -> u64 {
        self.manual_profile_epoch.load(Ordering::Acquire)
    }

    /// Returns `true` when the system is currently between `PrepareForSleep(true)` and `(false)`.
    pub fn is_suspended(&self) -> bool {
        self.suspended.load(Ordering::Acquire)
    }

    /// Updates the system suspend state flag.
    pub fn set_suspended(&self, sleeping: bool) {
        self.suspended.store(sleeping, Ordering::Release);
    }

    /// Returns `true` when at least one GUI client is actively subscribed.
    pub fn has_gui_subscribers(&self) -> bool {
        self.active_gui_subscribers.load(Ordering::Relaxed) > 0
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
