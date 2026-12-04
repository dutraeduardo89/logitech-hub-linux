//! Background hardware service for Pineapple Hub.

mod audio;
mod battery;
mod devices;
mod g403;
mod g733;
mod ipc;
mod notifications;
mod openrgb;
mod profiles;
mod state;

use std::sync::Arc;
use std::time::{Duration, Instant};

use pineapple_core::config::{AppConfig, default_config_path};
use pineapple_core::error::PineappleError;
use pineapple_core::ipc::default_socket_path;
use tokio::sync::{RwLock, watch};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

use crate::audio::WpctlAudioBackend;
use crate::battery::BatteryEngine;
use crate::g403::RatbagG403Backend;
use crate::g733::{G733Backend, HidapiG733Backend};
use crate::ipc::run_ipc_server;
use crate::notifications::{NotificationTracker, send_desktop_notification};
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

    let poll_interval = Duration::from_secs(config.poll_interval_secs.max(1));
    let socket_path = default_socket_path();
    info!(
        active_profile = %config.active_profile,
        poll_interval_secs = poll_interval.as_secs(),
        socket = %socket_path.display(),
        "starting pineapple-daemon"
    );

    let state = Arc::new(RwLock::new(DaemonState::new(config, config_path)));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let ipc_task = tokio::spawn(run_ipc_server(
        socket_path,
        Arc::clone(&state),
        shutdown_rx.clone(),
    ));
    let g733_task = tokio::spawn(run_g733_poll_loop(
        Arc::clone(&state),
        poll_interval,
        shutdown_rx.clone(),
    ));
    let g403_task = tokio::spawn(run_g403_poll_loop(
        Arc::clone(&state),
        poll_interval,
        shutdown_rx.clone(),
    ));
    let audio_task = tokio::spawn(run_audio_poll_loop(
        Arc::clone(&state),
        poll_interval,
        shutdown_rx,
    ));

    wait_for_shutdown_signal().await;
    info!("shutdown signal received");
    let _ = shutdown_tx.send(true);

    match ipc_task.await {
        Ok(Ok(())) => info!("IPC server stopped cleanly"),
        Ok(Err(err)) => error!(error = %err, "IPC server exited with error"),
        Err(err) => error!(error = %err, "IPC task panicked"),
    }

    if let Err(err) = g733_task.await {
        error!(error = %err, "G733 polling task panicked");
    }
    if let Err(err) = g403_task.await {
        error!(error = %err, "G403 polling task panicked");
    }
    if let Err(err) = audio_task.await {
        error!(error = %err, "Audio polling task panicked");
    }
    info!("pineapple-daemon stopped cleanly");
}

async fn run_g733_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut backend = Some(HidapiG733Backend::new());
    let mut engine = BatteryEngine::new();
    let mut notifier = NotificationTracker::new();
    let mut ticker = tokio::time::interval(poll_interval);
    let mut was_connected = false;

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        let mut active_backend = match backend.take() {
            Some(b) => b,
            None => continue,
        };

        let leds_enabled = state.read().await.status.g733.rgb.enabled;
        let poll_res = tokio::task::spawn_blocking(move || {
            let res = active_backend.poll_battery();
            let sidetone = if res.is_ok() {
                active_backend.get_sidetone().ok()
            } else {
                None
            };
            let timeout_min = if res.is_ok() {
                active_backend.get_inactive_timeout().ok()
            } else {
                None
            };
            (active_backend, res, sidetone, timeout_min)
        })
        .await;

        match poll_res {
            Ok((mut returned_backend, Ok(raw), sidetone, timeout_min)) => {
                let (is_connected, battery) =
                    engine.record_reading(raw, Instant::now(), leds_enabled);
                let reactive_cfg = {
                    let mut guard = state.write().await;
                    let prev_battery = guard.status.g733.battery.clone();
                    guard.status.g733.connected = is_connected;
                    guard.status.g733.battery = battery.clone();
                    if is_connected {
                        if let Some(st) = sidetone {
                            guard.status.g733.sidetone = Some(st);
                        }
                        if let Some(tm) = timeout_min {
                            guard.status.g733.inactive_timeout_min = Some(tm);
                        }
                    } else {
                        guard.status.g733.sidetone = None;
                        guard.status.g733.inactive_timeout_min = None;
                    }
                    if is_connected
                        && guard.status.g733.rgb.battery_reactive
                        && prev_battery != battery
                    {
                        Some(guard.status.g733.rgb.clone())
                    } else {
                        None
                    }
                };
                if let Some(rgb_cfg) = reactive_cfg {
                    let bat_clone = battery.clone();
                    let led_res = tokio::task::spawn_blocking(move || {
                        let res = returned_backend.set_rgb(&rgb_cfg, Some(&bat_clone));
                        (returned_backend, res)
                    })
                    .await;
                    match led_res {
                        Ok((b, Ok(()))) => backend = Some(b),
                        Ok((b, Err(err))) => {
                            backend = Some(b);
                            debug!(error = %err, "battery-reactive G733 LED update skipped");
                        }
                        Err(_) => backend = Some(HidapiG733Backend::new()),
                    }
                } else {
                    backend = Some(returned_backend);
                }
                if is_connected {
                    let notif_settings = state.read().await.config.notifications.clone();
                    for alert in notifier.evaluate(&battery, &notif_settings) {
                        if let Err(err) = send_desktop_notification(&alert).await {
                            warn!(error = %err, "failed to send desktop battery notification");
                        }
                    }
                }
                if is_connected && !was_connected {
                    info!("Logitech G733 connected");
                    was_connected = true;
                } else if !is_connected && was_connected {
                    info!("Logitech G733 offline");
                    was_connected = false;
                }
            }
            Ok((returned_backend, Err(err), _, _)) => {
                backend = Some(returned_backend);
                let battery = engine.on_disconnect();
                let mut guard = state.write().await;
                guard.status.g733.connected = false;
                guard.status.g733.battery = battery;
                guard.status.g733.sidetone = None;
                guard.status.g733.inactive_timeout_min = None;
                if was_connected {
                    info!("Logitech G733 disconnected");
                    was_connected = false;
                } else if !matches!(err, PineappleError::DeviceNotFound(_)) {
                    debug!(error = %err, "G733 poll failed");
                }
            }
            Err(err) => {
                error!(error = %err, "G733 blocking poll task failed");
                backend = Some(HidapiG733Backend::new());
            }
        }
    }
}

async fn run_g403_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let backend = RatbagG403Backend::new();
    let mut ticker = tokio::time::interval(poll_interval);
    let mut was_connected = false;

    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        match backend.read_state().await {
            Ok(mut g403_state) => {
                let mut guard = state.write().await;
                g403_state.rgb = guard.status.g403.rgb.clone();
                guard.status.g403 = g403_state;
                if !was_connected {
                    info!("Logitech G403 HERO connected via ratbagd");
                    was_connected = true;
                }
            }
            Err(err) => {
                let mut guard = state.write().await;
                guard.status.g403.connected = false;
                if was_connected {
                    info!("Logitech G403 HERO disconnected");
                    was_connected = false;
                } else {
                    debug!(error = %err, "G403 poll failed");
                }
            }
        }
    }
}

async fn run_audio_poll_loop(
    state: Arc<RwLock<DaemonState>>,
    poll_interval: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut ticker = tokio::time::interval(poll_interval);
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
                continue;
            }
        }

        match tokio::task::spawn_blocking(|| WpctlAudioBackend::new().read_state()).await {
            Ok(Ok(audio)) => {
                state.write().await.status.audio = audio;
            }
            Ok(Err(err)) => {
                debug!(error = %err, "wpctl audio poll failed");
            }
            Err(err) => {
                error!(error = %err, "audio polling task panicked");
            }
        }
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
